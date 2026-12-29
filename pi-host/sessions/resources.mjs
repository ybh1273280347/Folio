import fs from 'node:fs';
import path from 'node:path';
import {
  createEventBus, createMcpExtension, DefaultResourceLoader, getAgentDir,
  loadProjectContextFiles, SettingsManager,
} from '@earendil-works/pi-coding-agent';
import { measureAsync, measureParallel, measureSync, profileEnabled } from './profile.mjs';

// Pi 1.5.2 exposes the ResourceLoader contract, but not these individual loaders at package root.
const sdk = import.meta.resolve('@earendil-works/pi-coding-agent');
const { loadExtensionFromFactory, loadExtensions } = await measureAsync(
  'resources_import_extensions_loader',
  () => import(new URL('./core/extensions/loader.js', sdk)),
);
const { loadMcpConfig } = await measureAsync(
  'resources_import_mcp_config',
  () => import(new URL('./extensions/mcp/config.js', sdk)),
);
const { McpOAuthCredentialStore } = await measureAsync(
  'resources_import_mcp_oauth',
  () => import(new URL('./extensions/mcp/oauth.js', sdk)),
);
const { FileAuthStorageBackend } = await measureAsync(
  'resources_import_auth_storage',
  () => import(new URL('./core/auth-storage.js', sdk)),
);

export function folioMcp(agentDir) {
  return createMcpExtension({
    loadConfig: ctx => loadMcpConfig({ agentDir, cwd: ctx.cwd, projectTrusted: false }),
    credentials: new McpOAuthCredentialStore(
      new FileAuthStorageBackend(path.join(agentDir, 'mcp-auth.json')), agentDir,
    ),
    logPath: path.join(agentDir, 'mcp.log'),
  });
}

// DefaultResourceLoader.reload scans Pi packages and ~/.agents even with noSkills/noExtensions.
// Use the SDK's explicit resource API instead, with a fresh registry on every reload.
export function folioResources({ cwd, agentDir, appendSystemPromptOverride, extensionFactories }) {
  const eventBus = createEventBus();
  const contextDir = getAgentDir();
  let resources, extensions, agentsFiles, system, append;
  return {
    async reload() {
      resources = measureSync('resources_default_loader_ctor',
        () => new DefaultResourceLoader({ cwd, agentDir, settingsManager: SettingsManager.inMemory() }));
      const metadata = { source: 'local', scope: 'user', origin: 'top-level' };
      const prompts = path.join(contextDir, 'prompts');
      measureSync('resources_extend', () => resources.extendResources({
        skillPaths: [
          { path: path.resolve(import.meta.dirname, '../skills'), metadata },
          { path: path.join(agentDir, 'skills'), metadata },
        ],
        promptPaths: fs.existsSync(prompts) ? [{ path: prompts, metadata }] : [],
      }));
      agentsFiles = measureSync('resources_project_context', () => loadProjectContextFiles({ cwd, agentDir: contextDir }));
      measureSync('resources_system_prompts', () => {
        const systemPath = path.join(contextDir, 'SYSTEM.md');
        const appendPath = path.join(contextDir, 'APPEND_SYSTEM.md');
        system = fs.existsSync(systemPath) ? { path: systemPath, text: fs.readFileSync(systemPath, 'utf8') } : undefined;
        append = fs.existsSync(appendPath) ? { path: appendPath, text: fs.readFileSync(appendPath, 'utf8') } : undefined;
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
    getSkills: () => resources.getSkills(),
    getPrompts: () => resources.getPrompts(),
    getThemes: () => resources.getThemes(),
    getAgentsFiles: () => ({ agentsFiles }),
    getSystemPrompt: () => system?.text,
    getSystemPromptSource: () => system && ({ path: system.path }),
    getAppendSystemPrompt: () => appendSystemPromptOverride(append ? [append.text] : []),
    getAppendSystemPromptSources: () => append ? [{ path: append.path }] : [],
    extendResources: paths => resources.extendResources(paths),
  };
}
