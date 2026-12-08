// Single source of truth for the landing.
//
// The Android APK ships on every push to main (android-release.yml),
// which then redeploys this site with the latest release's version and
// date (deploy-landing.yml reads them from GitHub). The values after
// `||` only serve local builds.
export const APP_VERSION: string = import.meta.env.PUBLIC_APP_VERSION || '0.6.27';
// Release day of APP_VERSION (YYYY-MM-DD), shown next to the version.
export const APP_RELEASE_DATE: string = import.meta.env.PUBLIC_APP_RELEASE_DATE || '2026-12-08';
// Windows / Linux are still built on the release PC (they need the
// desktop updater key): pinned to the last release that has them.
export const DESKTOP_VERSION = '0.6.26';

export const GITHUB_OWNER = 'Alex-Lou';
export const GITHUB_REPO = 'Patotube';
export const GITHUB_BASE = `https://github.com/${GITHUB_OWNER}/${GITHUB_REPO}`;
export const GITHUB_API_RELEASES = `https://api.github.com/repos/${GITHUB_OWNER}/${GITHUB_REPO}/releases/latest`;

const desktopRelease = (asset: string) =>
  `${GITHUB_BASE}/releases/download/v${DESKTOP_VERSION}/${asset}`;

export const ASSETS = {
  windowsExe: `Patotube_${DESKTOP_VERSION}_x64-setup.exe`,
  android: 'Patotube.apk',
  linuxAppImage: `Patotube_${DESKTOP_VERSION}_amd64.AppImage`,
} as const;

export const DOWNLOAD_URLS = {
  windows: desktopRelease(ASSETS.windowsExe),
  // Always the newest APK, without waiting for a site rebuild.
  android: `${GITHUB_BASE}/releases/latest/download/${ASSETS.android}`,
  linux: desktopRelease(ASSETS.linuxAppImage),
} as const;
