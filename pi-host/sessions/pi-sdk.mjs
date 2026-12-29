const sdkEntry = import.meta.resolve('@earendil-works/pi-coding-agent');
const bundleUrl = new URL('./bundle/index.js', sdkEntry);

export const piSdkUrl = sdkEntry;
export const piBundleUrl = bundleUrl;

let bundlePromise;

/** Load Pi 1.5.2's shipped bundled SDK entry once so all host modules share the same runtime instances. */
export function loadPiSdk() {
  return bundlePromise ??= import(bundleUrl);
}
