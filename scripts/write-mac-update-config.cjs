const { existsSync, mkdirSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");

/**
 * electron-builder writes app-update.yml only when the target is a DMG or ZIP.
 * The release build signs a --dir bundle first, so this hook writes the public
 * GitHub feed before that signature. Without an owner it does nothing, which
 * keeps `pnpm dist:mac` unchanged.
 *
 * @param {import("app-builder-lib").AfterPackContext} context
 */
module.exports = async function writeMacUpdateConfig(context) {
  if (context.electronPlatformName !== "darwin") {
    return;
  }
  const publish = context.packager.config.publish;
  const config = Array.isArray(publish) ? publish[0] : publish;
  if (
    config == null ||
    config.provider !== "github" ||
    typeof config.owner !== "string" ||
    typeof config.repo !== "string" ||
    config.owner.length === 0 ||
    config.repo.length === 0
  ) {
    return;
  }
  const appPath = join(
    context.appOutDir,
    `${context.packager.appInfo.productFilename}.app`,
  );
  if (!existsSync(appPath)) {
    return;
  }
  const resources = join(appPath, "Contents", "Resources");
  mkdirSync(resources, { recursive: true });
  const body = [
    "provider: github",
    `owner: ${config.owner}`,
    `repo: ${config.repo}`,
    `updaterCacheDirName: ${context.packager.appInfo.updaterCacheDirName}`,
    "",
  ].join("\n");
  writeFileSync(join(resources, "app-update.yml"), body);
};
