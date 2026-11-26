# Canonical API snapshots

`ruskel-snapshot` records the public library API of selected Cargo packages.
The generated directory is stable input for Git history and review.

## Create a snapshot

Install the nightly toolchain and its `rustfmt` and `rust-docs-json` components. Ruskel selects the
toolchain's host target unless you pass `--target`.

```sh
rustup toolchain install nightly --component rustfmt,rust-docs-json
ruskel-snapshot \
  --workspace \
  --output ./api
```

Use `--workspace` from the workspace root or any member directory to capture
all workspace packages. Binary-only packages are reported as skipped. To select
specific packages, omit `--workspace` and pass `Cargo.toml` files or directories.

Each capture uses `nightly`, its current host target, and default Cargo features
unless you pass explicit options. Capture resolves these features for the whole
workspace, as [Feature resolution](#feature-resolution) describes. Updating the
nightly toolchain can change the generated snapshot:

```sh
ruskel-snapshot --workspace --output ./api
ruskel-snapshot --workspace --offline --output ./api
```

All selected workspaces need a usable `Cargo.lock`. Capture runs Cargo with
`--locked`. Offline capture also prevents Cargo from using the network.

## Select capture options

Options apply to one invocation. Repeat them in update and check commands when
the snapshot does not use the defaults.

```sh
ruskel-snapshot \
  --toolchain nightly \
  --target aarch64-apple-darwin \
  --output ./api \
  ./crates/*
```

A dated nightly remains available as an explicit override when a project
chooses to pin one.

Use `--features package/feature` for a multi-package capture. Separate multiple
features with commas. An unqualified feature is valid only when the command
selects one package.

```sh
ruskel-snapshot --features libruskel/extra,ruskel-mcp/tls --output ./api ./crates/*
ruskel-snapshot --no-default-features --features libruskel/extra --output ./api ./crates/*
```

`--all-features` conflicts with `--no-default-features` and `--features`.
`--no-default-features` can be used with `--features`.

## Feature resolution

Capture runs one `cargo rustdoc` command for each selected package. Ruskel sets
Cargo's unstable `feature-unification = "workspace"` mode for these commands.
Cargo then resolves features once for the whole Cargo workspace, as if the
command selected every member. The packages of one workspace share one feature
set, so Cargo builds each dependency once and not once for each package.

A snapshot thus records the features that the workspace build enables for a
package. This set can be larger than the defaults of the package. For example,
if one member enables an optional feature of another member, the snapshot of
the second member includes the items of that feature. This also applies to
members that the capture does not select, such as the packages of other
projects in the same Cargo workspace.

The capture options apply to this workspace build:

- `--all-features` enables every feature of every workspace member. This
  includes members that a captured package uses as dependencies.
- `--no-default-features` disables the defaults of the captured package. If
  another workspace member depends on this package with default features,
  Cargo keeps the defaults enabled.
- `--features package/feature` applies only to the command for that package.
  If the feature changes the features of a dependency, Cargo builds that
  dependency again for this package.

Ruskel sets the mode through Cargo environment variables. These values replace
inherited values and take precedence over Cargo configuration files. A Cargo
that does not support the mode ignores them and resolves features for each
package separately.

## Read a catalogue

Open `api/index.md` first. It lists library crates in workspace dependency order. Each section
states the crate's purpose, publication policy, item count, workspace edges, and exposed crates.
Binary-only packages appear after the libraries.

Each crate has one `.rs` file. Its card names the package, publication policy, declared features,
binary targets, workspace dependencies, and workspace dependents. `Unnameable` lists local types
used in public signatures that have no public path. Treat each entry as an API finding.

The `use` block after the crate docs lists foreign types used by the catalogue. It acts as a
legend for the whole file, including nested modules. A new `use` line in a diff shows new public
coupling. The display path uses the public facade when the capture can resolve it.
Without rustdoc data for an external dependency, a type may appear under its defining crate
instead of a re-exporting facade. Check source when the facade matters.

Within each module, re-exports come first, then constants and statics, traits, types, functions,
macros, and submodules. A type's inherent methods and trait impls follow its declaration. Trait
impls show conformance, conditions, and associated items without repeating methods. A declaration
ends with a semicolon. A provided trait method keeps `{}`. `/* private fields */`, `impl !Send`,
`impl !Sync`, `// Not dyn-compatible.`, and `// Sealed.` state boundary facts.

The catalogue records one capture profile, not every feature or target. It omits uses inside
function bodies and dependents from other workspaces. Search source to confirm callers and
behavior. A rolling nightly or host target can change captured APIs.

## Ownership and reports

Every generated Rust file starts with this line:

```rust
// @generated by `ruskel-snapshot`; do not edit.
```

Update mode refuses unexpected files, destination symlinks, and generated-file symlinks. Ruskel
also owns `index.md` when its first line is the exact generated Markdown header. Other Markdown
files remain unexpected. Do not put hand-written files in the generated directory.

The command prints generated crate files, removed or unexpected paths,
interrupted backups, and skipped packages. The status field has these values:

- `changed`: the file is new or has different bytes.
- `unchanged`: the stored and captured bytes are identical.
- `removed`: an old generated file is absent from the new capture. This also
  reports the generated `.ruskel-snapshot.toml` used by earlier versions.
- `unexpected`: a path in the destination does not have the generated header.
- `interrupted`: a validated backup shows an incomplete directory swap.
- `skipped`: a selected package has no library or procedural-macro target.

Binary-only packages do not fail a mixed capture. Capture fails if all selected
packages are binary-only. Public items with `#[doc(hidden)]` remain in the
snapshot because Rust visibility defines the captured surface.

External re-exports without inline rustdoc definitions remain `pub use`
declarations, including aliases and globs. Their dependency APIs are not expanded
at that occurrence. Workspace capture records selected dependency packages in
their own snapshot files. Unknown references and missing local definitions still
fail capture.

Update mode writes a complete sibling tree and swaps it into place. A process
stop between the two renames can leave one validated backup. The next update
restores or removes that backup. Check mode never performs recovery. It reports
the backup as `interrupted` drift.

## Check and automate snapshots

Check mode performs capture and comparison without changing the destination:

```sh
ruskel-snapshot --workspace --check --output ./api
```

Status 0 means that the snapshot is current. Status 1 means that check mode
found drift. Status 2 means that arguments, discovery, capture, or storage
failed.

This pre-commit hook rejects unstaged snapshot inputs. It updates `api/` but
never stages files. The commit stops if the generated change is not staged.

```sh
#!/bin/sh
set -eu

if ! git diff --quiet -- Cargo.lock ':(glob)**/Cargo.toml' ':(glob)**/*.rs' ':(exclude,glob)api/**' ||
   test -n "$(git ls-files --others --exclude-standard -- Cargo.lock ':(glob)**/Cargo.toml' ':(glob)**/*.rs' ':(exclude,glob)api/**')"
then
    echo "snapshot inputs have unstaged changes; stage or restore them first" >&2
    exit 1
fi

ruskel-snapshot --workspace --output ./api

if ! git diff --quiet -- api ||
   test -n "$(git ls-files --others --exclude-standard -- api)"
then
    echo "api snapshot changed; review and stage api/ before committing" >&2
    exit 1
fi
```

For partial staging, run capture against a temporary checkout of the index.
The second checkout preserves the staged snapshot for comparison.

```sh
#!/bin/sh
set -eu

work=$(mktemp -d "${TMPDIR:-/tmp}/ruskel-snapshot-index.XXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM
mkdir "$work/source" "$work/expected"
git checkout-index --all --prefix="$work/source/"
git checkout-index --all --prefix="$work/expected/"
(
    cd "$work/source"
    ruskel-snapshot --workspace --output ./api
)
diff -ru "$work/expected/api" "$work/source/api"
```

CI uses the same package selection in check mode:

```sh
ruskel-snapshot --workspace --check --output ./api
```

Ruskel does not install hooks, stage files, or modify Git configuration.
