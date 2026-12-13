/**
 * Checks for a new Biome release and, when there is one, bumps the
 * dependency and runs the checks. It doesn't commit or publish anything: the
 * daily maintenance automation runs it locally, then does any fixing, review,
 * PR and release itself.
 *
 * Exits with code 1 when the checks fail after a bump.
 */
import { $, CargoToml, semver } from "automation";
import { Octokit } from "octokit";

const rootDirPath = $.path(import.meta.dirname!).parentOrThrow();
const cargoToml = new CargoToml(rootDirPath.join("Cargo.toml"));
const cargoTomlVersion = getBiomeCargoTomlTag(cargoToml.text());

$.logStep("Getting latest version...");
const latestTag = await getLatestBiomeTag();
if (cargoTomlVersion.tag === latestTag.tag) {
  $.log("No new update found. Exiting.");
  Deno.exit(0);
}

$.log("Found new version.");
$.logStep("Updating rust-toolchain.toml...");
await updateRustToolchain(latestTag.tag);
$.logStep("Updating Cargo.toml...");
const isPatchBump = cargoTomlVersion.version.major === latestTag.version.major
  && cargoTomlVersion.version.minor === latestTag.version.minor;
cargoToml.replaceAll(cargoTomlVersion.tag, latestTag.tag);
// re-resolve the biome crates in Cargo.lock now, so a dependency the new tag
// needs a newer version of (ex. serde_json) gets unlocked. Otherwise the
// checks fail on the stale lockfile. One crate is enough: cargo updates every
// crate from the same git source together.
$.logStep("Updating Cargo.lock...");
await $`cargo update -p biome_formatter`;

// a failing check is left for the maintenance automation to fix, and it also
// reviews every minor bump for new or changed options, so this only reports.
$.logStep("Running checks (test + clippy + wasm build)...");
const checks = await runChecks();
const summary = `Updated Biome ${cargoTomlVersion.tag} -> ${latestTag.tag} (${isPatchBump ? "patch" : "minor"}).`;
if (!checks.passed) {
  $.log(checks.output);
  $.logError("Error", `${summary} Checks failed.`);
  Deno.exit(1);
}
$.log(`${summary} Checks passed.`);

// the checks a release has to pass. clippy denies warnings like CI does, and
// the wasm release build is included because that is what actually ships.
// `inheritPiped` + `captureCombined` streams the output live while also
// capturing it for the summary at the end.
async function runChecks(): Promise<{ passed: boolean; output: string }> {
  const results = [];
  for (const command of checkCommands()) {
    results.push(await capture(command()));
  }
  const failures = results.filter((r) => r.code !== 0);
  return {
    passed: failures.length === 0,
    output: failures.map((r) => r.combined).join("\n\n"),
  };
}

function capture(command: ReturnType<typeof $>) {
  return command
    .stdout("inheritPiped")
    .stderr("inheritPiped")
    .captureCombined()
    .noThrow();
}

// a function (not a top-level const) so it is hoisted -- `runChecks` is called
// from top-level code above before a const declared here would be initialized.
function checkCommands() {
  return [
    () => $`cargo test`,
    () => $`cargo clippy --all-targets --all-features -- -D warnings`,
    () => $`cargo build --target wasm32-unknown-unknown --features wasm --release`,
  ];
}

function getBiomeCargoTomlTag(text: string) {
  const match = text.match(/git = \"https:\/\/github.com\/biomejs\/biome\", tag = \"([^\"]+)\"/);
  const tag = match?.[1];
  if (tag == null) {
    throw new Error("Could not find tag in Cargo.toml.");
  }
  $.logLight("Found tag in Cargo.toml:", tag);
  return {
    tag,
    version: tagToVersion(tag),
  };
}

async function getLatestBiomeTag() {
  const tags = await getGitTags();
  $.logLight("Found tags:\n" + tags.map(v => ` * ${v}`).join("\n"));
  const versionWithTag = tags
    .filter(tag => /^@biomejs\/biome@[0-9]+\.[0-9]+\.[0-9]+$/.test(tag))
    .map(tag => ({ tag, version: tagToVersion(tag) }));
  versionWithTag.sort((a, b) => semver.compare(a.version, b.version));
  const latestTag = versionWithTag.at(-1);
  if (latestTag == null) {
    throw new Error("Could not find tag.");
  }
  $.logLight("Latest tag:", latestTag.tag);
  return latestTag;
}

function tagToVersion(tag: string) {
  return semver.parse(tag.replace(/^@biomejs\/biome@/, ""));
}

async function updateRustToolchain(tag: string) {
  const content = await $.request(
    `https://api.github.com/repos/biomejs/biome/contents/rust-toolchain.toml?ref=${encodeURIComponent(tag)}`,
  ).header(getGitHubHeaders()).text();
  const match = content.match(/channel\s*=\s*"([^"]+)"/);
  if (match == null) {
    throw new Error("Could not find channel in biome's rust-toolchain.toml.");
  }
  const biomeRustVersion = match[1];
  const toolchainPath = rootDirPath.join("rust-toolchain.toml");
  const localContent = toolchainPath.readTextSync();
  const localMatch = localContent.match(/channel\s*=\s*"([^"]+)"/);
  if (localMatch == null) {
    throw new Error("Could not find channel in local rust-toolchain.toml.");
  }
  if (localMatch[1] !== biomeRustVersion) {
    $.log(`Updating Rust toolchain: ${localMatch[1]} -> ${biomeRustVersion}`);
    toolchainPath.writeTextSync(localContent.replace(localMatch[0], `channel = "${biomeRustVersion}"`));
  } else {
    $.log(`Rust toolchain already at ${biomeRustVersion}.`);
  }
}

async function getGitTags(): Promise<string[]> {
  const client = new Octokit({ auth: Deno.env.get("GITHUB_TOKEN") });
  const tags = await client.paginate("GET /repos/{owner}/{repo}/tags", {
    owner: "biomejs",
    repo: "biome",
    per_page: 100,
  });
  return tags.map(tag => tag.name);
}

// Asks the GitHub API for raw file content. It authenticates when there's a
// token, since unauthenticated requests get rate limited on the runners' shared IPs.
function getGitHubHeaders(): Record<string, string> {
  const token = Deno.env.get("GITHUB_TOKEN");
  return {
    accept: "application/vnd.github.raw+json",
    ...(token ? { authorization: `Bearer ${token}` } : {}),
  };
}
