// Prepare the generated Android project for a small RELEASE apk.
//
// Why: CI built `--debug`, so the Rust library shipped unstripped with debug
// symbols — 220.9 MB of the 229 MB apk was one arm64 .so. The apk already
// carried a single ABI (aarch64); size was never an ABI problem. Release
// uses Cargo's [profile.release] (strip + LTO) plus R8 minify/shrink here.
//
// Signing: with ANDROID_KEYSTORE_BASE64 + passwords in env (GitHub Secrets)
// the release is signed with the owner's key. Without them it falls back to
// the debug key so the apk stays installable for size testing — that build
// must NOT be published as the signed release (docs/RELEASE-SIGNING.md).
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const root = process.cwd();
const gradlePath = join(root, 'src-tauri/gen/android/app/build.gradle.kts');
if (!existsSync(gradlePath)) {
  console.error('gen/android missing — run `npx tauri android init --ci` first');
  process.exit(1);
}
let gradle = readFileSync(gradlePath, 'utf8');

const hasKeystore = Boolean(process.env.ANDROID_KEYSTORE_BASE64);
if (hasKeystore) {
  const keystorePath = join(root, 'src-tauri/gen/android/keystore.jks');
  writeFileSync(keystorePath, Buffer.from(process.env.ANDROID_KEYSTORE_BASE64, 'base64'));
  writeFileSync(
    join(root, 'src-tauri/gen/android/keystore.properties'),
    [
      `storeFile=${keystorePath}`,
      `storePassword=${process.env.ANDROID_KEYSTORE_PASSWORD ?? ''}`,
      `keyAlias=${process.env.ANDROID_KEY_ALIAS ?? ''}`,
      `keyPassword=${process.env.ANDROID_KEY_PASSWORD ?? ''}`,
      '',
    ].join('\n'),
  );
  console.log('::notice title=apk signing::owner keystore from secrets');
} else {
  console.log('::warning title=apk signing::no keystore secrets — release apk signed with DEBUG key, size-test only, do not publish');
}

if (!gradle.includes('android-release.mjs')) {
  const signing = hasKeystore
    ? `
    // android-release.mjs: owner signing from keystore.properties
    signingConfigs {
        create("release") {
            val props = java.util.Properties()
            val propsFile = rootProject.file("keystore.properties")
            if (propsFile.exists()) props.load(propsFile.inputStream())
            storeFile = props.getProperty("storeFile")?.let { file(it) }
            storePassword = props.getProperty("storePassword")
            keyAlias = props.getProperty("keyAlias")
            keyPassword = props.getProperty("keyPassword")
        }
    }`
    : `
    // android-release.mjs: no owner keystore yet — debug signing, size-test only
    signingConfigs {
        create("release") {
            initWith(getByName("debug"))
        }
    }`;
  // Insert signingConfigs + release build type inside the android {} block,
  // right before its closing of buildTypes if present, else after defaultConfig.
  if (gradle.includes('buildTypes')) {
    gradle = gradle.replace(/(\s*)buildTypes\s*\{/, `${signing}\n$1buildTypes {`);
  } else {
    gradle = gradle.replace(/(\n\}\s*)$/, `${signing}\n$1`);
  }
  // Release: minify + shrink resources + the release signing config.
  gradle = gradle.replace(
    /getByName\("release"\)\s*\{[^}]*\}/,
    `getByName("release") {
            isMinifyEnabled = true
            isShrinkResources = true
            signingConfig = signingConfigs.getByName("release")
        }`,
  );
  if (!gradle.includes('isMinifyEnabled')) {
    gradle = gradle.replace(
      /buildTypes\s*\{/,
      `buildTypes {
        getByName("release") {
            isMinifyEnabled = true
            isShrinkResources = true
            signingConfig = signingConfigs.getByName("release")
        }`,
    );
  }
  // One ABI only: arm64-v8a (every phone the shop uses). No x86/armv7 copies.
  if (!gradle.includes('abiFilters')) {
    gradle = gradle.replace(
      /defaultConfig\s*\{/,
      `defaultConfig {
        ndk { abiFilters += listOf("arm64-v8a") }`,
    );
  }
  writeFileSync(gradlePath, gradle);
  console.log('android release gradle prepared (minify, shrink, arm64-v8a only)');
} else {
  console.log('android release gradle already prepared');
}
