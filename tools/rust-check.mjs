// One Rust version for the whole repository. rust-toolchain.toml names it; the Dockerfile and every CI
// job that installs Rust must use the same one, so a new Rust arrives only in a change that moves them.
//   node tools/rust-check.mjs         checks
//   node tools/rust-check.mjs --env   prints RUST=<version> for $GITHUB_ENV
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const root = join(import.meta.dirname, '..');
const read = (p) => readFileSync(join(root, p), 'utf8');
const version = read('rust-toolchain.toml').match(/^channel = "(\d+\.\d+\.\d+)"$/m)?.[1];
if (!version) {
  console.error('rust-toolchain.toml: channel must be a full version, like "1.2.3".');
  process.exit(1);
}
if (process.argv[2] === '--env') {
  console.log(`RUST=${version}`);
  process.exit(0);
}

const bad = [];
const images = [...read('Dockerfile').matchAll(/^FROM rust:([^-@\s]+)/gm)];
if (!images.length) bad.push('Dockerfile: no "FROM rust:<version>" line was found.');
for (const [, v] of images) {
  if (v !== version) bad.push(`Dockerfile builds with Rust ${v}; rust-toolchain.toml says ${version}.`);
}
for (const file of readdirSync(join(root, '.github/workflows'))) {
  const steps = read(`.github/workflows/${file}`).split(/^ {6}- /m);
  if (steps.some((s) => s.includes('dtolnay/rust-toolchain@') && !s.includes('toolchain: ${{ env.RUST }}'))) {
    bad.push(`.github/workflows/${file}: a Rust install step must use "toolchain: \${{ env.RUST }}".`);
  }
}
if (bad.length) {
  console.error(bad.join('\n'));
  process.exit(1);
}
console.log(`Rust ${version} in rust-toolchain.toml, the Dockerfile and the workflows.`);
