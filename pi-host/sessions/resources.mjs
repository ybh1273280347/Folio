import fs from 'node:fs';
import path from 'node:path';
import { loadPiSdk, piSdkUrl } from './pi-sdk.mjs';
import { measureAsync, measureParallel, measureSync, profileEnabled } from './profile.mjs';

// Pi 1.5.2 exposes the ResourceLoader contract, but not these individual loaders at package root.
const sdk = piSdkUrl;
const [
  {
    createEventBus, createMcpExtension, DefaultResourceLoader, getAgentDir,
    loadProjectContextFiles, SettingsManager,
  },
  { loadExtensionFromFactory, loadExtensions },
  { loadMcpConfig },
] = await measureParallel('resources_module_imports', [
  { name: 'sdk_bundle', run: () => loadPiSdk() },
  { name: 'extensions_loader', run: () => import(new URL('./core/extensions/loader.js', sdk)) },
  { name: 'mcp_config', run: () => import(new URL('./extensions/mcp/config.js', sdk)) },
]);

let mcpOAuthModules;
function loadMcpOAuthModules() {
  return mcpOAuthModules ??= measureParallel('resources_mcp_oauth_imports', [
    { name: 'mcp_oauth', run: () => import(new URL('./extensions/mcp/oauth.js', sdk)) },
    { name: 'auth_storage', run: () => import(new URL('./core/auth-storage.js', sdk)) },
  ]);
}

function hasUserExtensions(agentDir) {
  const dir = path.join(agentDir, 'extensions');
  if (!fs.existsSync(dir)) return false;
  return fs.readdirSync(dir).some(name => /\.[jt]s$/.test(name));
}

const BUILTIN_SKILLS_DIR = path.resolve(import.meta.dirname, '../skills');
let staticBaseCache;
const textFileCache = new Map();

function dirFingerprint(dir, acc = []) {
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch (error) {
    if (error.code === 'ENOENT' || error.code === 'ENOTDIR') {
      acc.push(`${dir}\0missing`);
      return acc;
    }
    throw error;
  }
  entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  acc.push(`${dir}\0dir:${entries.length}`);
  for (const entry of entries) {
    const full = path.join(dir, entry.name);
    const stat = fs.statSync(full, { throwIfNoEntry: false });
    if (!stat) {
      acc.push(`${full}\0gone`);
      continue;
    }
    if (stat.isDirectory()) {
      dirFingerprint(full, acc);
    } else {
      acc.push(`${full}\0f:${stat.size}:${stat.mtimeMs}:${stat.ctimeMs}`);
    }
  }
  return acc;
}

function readCachedTextFile(filePath) {
  const stat = fs.statSync(filePath, { throwIfNoEntry: false });
  if (!stat || !stat.isFile()) {
    textFileCache.delete(filePath);
    return undefined;
  }
  const stamp = `${stat.size}:${stat.mtimeMs}:${stat.ctimeMs}`;
  const cached = textFileCache.get(filePath);
  if (cached?.stamp === stamp) return cached.entry;
  const entry = { path: filePath, text: fs.readFileSync(filePath, 'utf8') };
  textFileCache.set(filePath, { stamp, entry });
  return entry;
}

function loadStaticBaseResources(cwd, agentDir, contextDir) {
  const userSkillsDir = path.join(agentDir, 'skills');
  const promptsDir = path.join(contextDir, 'prompts');
  const hasPrompts = fs.existsSync(promptsDir);
  const stamp = [
    ...dirFingerprint(BUILTIN_SKILLS_DIR),
    ...dirFingerprint(userSkillsDir),
    ...(hasPrompts ? dirFingerprint(promptsDir) : [`${promptsDir}\0missing`]),
  ].join('\n');
  if (staticBaseCache?.stamp === stamp) {
    return { ...staticBaseCache, cacheHit: true };
  }
  const metadata = { source: 'local', scope: 'user', origin: 'top-level' };
  const basePaths = {
    skillPaths: [
      { path: BUILTIN_SKILLS_DIR, metadata },
      { path: userSkillsDir, metadata },
    ],
    promptPaths: hasPrompts ? [{ path: promptsDir, metadata }] : [],
  };
  const resources = measureSync('resources_default_loader_ctor',
    () => new DefaultResourceLoader({ cwd, agentDir, settingsManager: SettingsManager.inMemory() }));
  measureSync('resources_extend', () => resources.extendResources(basePaths));
  staticBaseCache = {
    stamp,
    basePaths,
    skills: resources.getSkills(),
    prompts: resources.getPrompts(),
    themes: resources.getThemes(),
  };
  return { ...staticBaseCache, cacheHit: false };
}

export async function folioMcp(agentDir) {
  const needsCredentials = fs.existsSync(path.join(agentDir, 'mcp.json')) || hasUserExtensions(agentDir);
  let credentials;
  if (needsCredentials) {
    const [{ McpOAuthCredentialStore }, { FileAuthStorageBackend }] = await loadMcpOAuthModules();
    credentials = new McpOAuthCredentialStore(
      new FileAuthStorageBackend(path.join(agentDir, 'mcp-auth.json')), agentDir,
    );
  }
  return createMcpExtension({
    loadConfig: ctx => loadMcpConfig({ agentDir, cwd: ctx.cwd, projectTrusted: false }),
    ...(credentials ? { credentials } : {}),
    logPath: path.join(agentDir, 'mcp.log'),
  });
}

// DefaultResourceLoader.reload scans Pi packages and ~/.agents even with noSkills/noExtensions.
// Use the SDK's explicit resource API instead, with a fresh registry on every reload.
export function folioResources({ cwd, agentDir, appendSystemPromptOverride, extensionFactories }) {
  const eventBus = createEventBus();
  const contextDir = getAgentDir();
  let baseSnapshot, overlayResources, extensions, agentsFiles, system, append;
  return {
    async reload() {
      overlayResources = undefined;
      baseSnapshot = measureSync('resources_static_base', () => loadStaticBaseResources(cwd, agentDir, contextDir));
      // Extensions can edit individual entries, including nested source metadata.
      baseSnapshot.skills = structuredClone(baseSnapshot.skills);
      baseSnapshot.prompts = structuredClone(baseSnapshot.prompts);
      agentsFiles = measureSync('resources_project_context', () => loadProjectContextFiles({ cwd, agentDir: contextDir }));
      measureSync('resources_system_prompts', () => {
        system = readCachedTextFile(path.join(contextDir, 'SYSTEM.md'));
        append = readCachedTextFile(path.join(contextDir, 'APPEND_SYSTEM.md'));
      });

      const dir = path.join(agentDir, 'extensions');
      const files = fs.existsSync(dir) ? fs.readdirSync(dir)
        .filter(name => /\.[jt]s$/.test(name)).map(name => path.join(dir, name)) : [];
      extensions = await measureAsync('resources_load_user_extensions',
        () => loadExtensions(files, cwd, eventBus),
        profileEnabled ? { fileCount: files.length } : undefined);
      for (const [i, factory] of extensionFactories.entries()) {
        const label = factory.profileName ?? `inline_${i + 1}`;
        extensions.extensions.push(await measureAsync(`resources_inline_ext_${label}`,
          () => loadExtensionFromFactory(factory, cwd, eventBus, extensions.runtime, `<inline:${i + 1}>`)));
      }
    },
    getExtensions: () => extensions,
    getSkills: () => overlayResources
      ? overlayResources.getSkills()
      : { skills: [...baseSnapshot.skills.skills], diagnostics: [...baseSnapshot.skills.diagnostics] },
    getPrompts: () => overlayResources
      ? overlayResources.getPrompts()
      : { prompts: [...baseSnapshot.prompts.prompts], diagnostics: [...baseSnapshot.prompts.diagnostics] },
    getThemes: () => overlayResources
      ? overlayResources.getThemes()
      : { themes: [...baseSnapshot.themes.themes], diagnostics: [...baseSnapshot.themes.diagnostics] },
    getAgentsFiles: () => ({ agentsFiles }),
    getSystemPrompt: () => system?.text,
    getSystemPromptSource: () => system && ({ path: system.path }),
    getAppendSystemPrompt: () => appendSystemPromptOverride(append ? [append.text] : []),
    getAppendSystemPromptSources: () => append ? [{ path: append.path }] : [],
    extendResources: paths => {
      if (!paths?.skillPaths?.length && !paths?.promptPaths?.length && !paths?.themePaths?.length) return;
      if (!overlayResources) {
        overlayResources = new DefaultResourceLoader({ cwd, agentDir, settingsManager: SettingsManager.inMemory() });
        overlayResources.extendResources(baseSnapshot.basePaths);
      }
      overlayResources.extendResources(paths);
    },
  };
}
