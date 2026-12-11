# Bazel and Nix integration

Bazel owns the project build graph and host tests. The project structure is Haskell/Rust, with C limited to technically necessary boundaries. The preserved viewer's Rust extension currently builds through the locked Nix package. Nix/devenv provides pinned compilers, libraries and validation tools. Supported build hosts are Linux x86_64 and macOS on Apple silicon with Nix, and Windows through WSL 2 with the Linux instructions ([macOS host](#macos-host)); no host platform is a firmware target.

## Pinned inputs

- `.bazelversion` selects Bazel 7.6.0, matching the `bazel_7` package in `devenv.nix`.
- `MODULE.bazel` selects Haskell rules 1.0 and Nixpkgs rules 0.14.0, plus C/shell/platform support. `MODULE.bazel.lock` records resolved module metadata and extension inputs. The Nix C/POSIX modules come from integrity-checked subdirectories of the upstream release archive.
- `nixpkgs.nix` reads the `nixpkgs-src` revision and NAR hash directly from `devenv.lock`. It imports that source with no user overlays through the Nixpkgs rules. `ghc.nix` selects GHC 9.10.3 with Aeson 2.2.4.1, Attoparsec 0.14.4, cryptohash-sha256 0.11.102.1 and zlib 0.7.1.1 from that exact package set; both devenv and Bazel use it. `//host:cryptohash-sha256` is visible to `//emulation`, whose native case suites hash in process, and `//matching`. `repositories.bzl` also declares GCC, Unicorn, jq, and check-jsonschema repositories from this input.
- `fuji-usb.nix` (`lab_fuji_usb`) builds [the transport's USB provider](../transport/README.md#native-provider), `transport/usb`, as a static library and runs its unit tests.
- `exr2-gcc.nix` (`lab_exr2_gcc`) builds the EXR II matching compilers, GNU GCC 4.6.4 and 4.4.7 for `arm-linux-gnueabi` with binutils 2.24, from GNU release archives with the same nixpkgs, following x70view's Linux recipe and, on macOS, its macOS recipe with x70view's three host patches in `exr2-gcc/`. `exr2-gcc/host-qsort.c` is x70view's stable host `qsort`, linked into binutils and GCC 4.4.7. The layout is `gcc-4.6.4/`, `gcc-4.4.7/` and `binutils/`, used by [`//matching:pilot`](../matching/README.md).
- `recorder-python.nix` declares the embedded CPython runtime (`lab_recorder_python`): the same Python with NumPy and Unicorn as the viewer's devenv Python, its headers and a header carrying the declared environment, base interpreter, ABI and version. `//emulation:embedded-python-lib` loads the declared base interpreter's `libpython` at run time and calls its C API from Haskell; the cardless RAM-push bridge refuses to start when the loaded interpreter differs from the declaration.
- `ram-push-toolchain-paths.nix` records the RAM-push relink tools' resolved store paths in `store-path` files (`lab_ram_push_toolchain_paths`). `//host/firmware:ram-push-toolchain-module` and `//emulation:fujimod-paths-module` read those files instead of resolving tool binaries, so a rebuild at a new store path changes their action keys and reruns the generated source.
- `rules-haskell-nix.patch` changes two Nix integration dependencies in the released Haskell module from development-only to ordinary dependencies. This gives the non-root module's Nix macros the repository visibility they need. It changes no compiler or runtime code.

Bazel 7 is deliberate: the released Haskell/POSIX integration still uses APIs removed in Bazel 8. Upgrade the rules and Bazel together after validating the Nix toolchains, Haskell binary, C library discovery, and tests. Do not replace the pinned toolchains with compilers selected implicitly from the host `PATH`.

## Commands

```sh
devenv shell -- host-build build //...
devenv shell -- host-build test //...
devenv shell -- host-build run //transport:camera -- --help
devenv shell -- host-build run //emulation:unicorn-info
```

`host-build [--output_base=PATH] COMMAND [ARGUMENT...]` (`//emulation:host-build`, which devenv also puts on PATH through `host-build.nix`) is the supported way to run a Bazel build, test or run. Two admitted commands may run concurrently, using exclusive byte-range locks at offsets 0 and 1 of `~/.cache/xm1-host-build/build.lock`, shared by every checkout. A third command waits for a lane. Legacy launchers take a whole-file lock and serialize against both lanes. Each lane releases on process exit and cleans only its own predecessor scope.

On first contention and observed owner changes, stderr names a kernel-sampled conflicting holder PID, command name and working directory when readable. An observed explicit `--output_base` also supplies the existing `command.log` path. Metadata reads are bounded; cut, oversized or non-ASCII/control-byte output bases remain unavailable rather than becoming altered paths. A changed owner during metadata collection has no associated details. These are best-effort samples, not atomic ownership receipts or a census of both lanes, and never authorize stopping a holder. Unchanged observations stay quiet. Exercise overlap, saturation, holder death, owner changes, legacy-lock interoperability and exit status with `devenv shell -- host-build test --jobs=4 --local_test_jobs=2 //emulation:host-build-tests`.

After admission, `host-build` runs `bazel --batch` in a `systemd-run --user --scope` with default `MemoryMax=12G`, `MemorySwapMax=8G` and `OOMPolicy=stop`, adding `--jobs=4 --local_resources=memory=3072` before the caller's options. Batch mode keeps Bazel's JVM and actions inside the scope and leaves no server behind. In a worktree at `latent-image-worktrees/NAME` the output base is `~/.cache/bazel/latent-image-NAME`, in the main checkout Bazel's default; `--output_base` overrides it. `run` builds with `--script_path`, releases the lock and then executes the target, so an emulator target takes its slot after the build. `host-build` refuses to start inside an emulator slot or inside another admitted command, so a slot holder never waits for the build lock. A command example in this repository that calls `bazel build`, `test` or `run`, with or without `--batch`, `--output_base` and `--jobs`, runs as `host-build` with the same command, targets and options.

Before starting Bazel, `host-build` enforces the existing `XM1_STORAGE_MIN_FREE` reserve, default 100 GiB, on the host cache filesystem. The check runs after lock acquisition and abandoned-scope cleanup, independently of optional aggregate accounting. An invalid reserve, failed probe or insufficient free space exits 75 without starting Bazel. It does not terminate an admitted build or constrain writers on another filesystem. Below the reserve, invoke an already-built maintenance executable directly rather than trying to build it through `host-build`.

The last stderr line is `host-build verdict` followed by a JSON object. `verdict` is `passed`, `failed` (Bazel's exit status is kept), `interrupted` (Bazel's exit 8), `resource-failure` or `unknown`. `resource_failure` is `oom-kill` when the scope's systemd `Result` is `oom-kill`, read before systemd collects the unit, or `nix-daemon-oom-kill` when a failed command coincides with a rise in `nix-daemon.service`'s `memory.events` `oom_kill`; a resource failure exits 75 and is not a firmware or emulator discrepancy. An unreadable unit status is `unit_result` `unknown`, never success. `memory_max` and `memory_swap_max` are the scope's caps; `reserved_memory_bytes` is its RAM reservation and `MemoryHigh`, and excludes swap. The object also carries the lock wait, which includes the wait for memory, wall time, the scope's CPU time and memory peak and the Nix daemon's CPU time during the command, which includes any concurrent Nix builds outside admission.

Builds and verification reserve RAM from one budget equal to the host's physical RAM less an 8 GiB host reserve for the desktop, browser, agent sessions and page cache (`Emulation.HostAdmission`), read at each admission from `MemTotal` in `/proc/meminfo` on Linux and `hw.memsize` on macOS. Swap caps (`MemorySwapMax`) remain per-scope cgroup limits and are not reserved. Reservations use 256 MiB tokens in `~/.cache/xm1-host-memory/memory.lock`; the budget is physical RAM less the reserve, rounded down to whole tokens and never below one token. Acquisition is all-or-none under `gate.lock`; class concurrency is an additional ceiling. A scope whose RAM cap exceeds the budget is refused rather than queued. `XM1_HOST_MEMORY_BUDGET` lowers the budget for one invocation; it must be between 256 MiB and the default budget.

A scope reserves its expected peak, not its cap. The key is `XM1_RUN_LABEL` for slot runs (the program and arguments when unset) and the command and targets for `host-build`; each scope's cgroup `memory.peak` is recorded at exit in `~/.cache/xm1-host-memory/history`, and the next scope with the same key reserves 1.25 times that peak, rounded up to tokens and at most its cap. A key's first run reserves 1.25 times the 90th-percentile recorded peak of its class (full-system, native or build), rounded up to tokens and at most its cap, and reserves its cap only when its class has no record. The reservation is also the scope's `MemoryHigh`, so a scope above its estimate is throttled and swapped before `MemoryMax` kills it, and its real peak is recorded. A scope with an OOM kill in its cgroup (`oom_kill` in `memory.events`, which also counts global OOM kills, or systemd result `oom-kill` for `host-build`) records its RAM plus swap peak, at least its RAM cap, so the key's next run reserves its cap. A scope is admitted only when its tokens fit the budget and `MemAvailable`, which already excludes the desktop's current use, less a 3 GiB live headroom and less every admitted scope's outstanding reservation covers them, re-checked every half second; the 8 GiB reserve stays on the token budget. A scope's outstanding reservation is its held tokens less its cgroup's `memory.current` and `memory.swap.current`, at least zero, and zero once its cgroup is gone; swap counts as used because zram swap still occupies RAM. A waiter that fits first defers for up to three polls to any smaller waiting reservation, so the smallest of several waiters that fit goes first while a smaller waiter that cannot fit blocks no one. A waiter that has waited 20 minutes (`XM1_HOST_ADMISSION_AGING_SECONDS`) becomes a priority waiter: it no longer defers to smaller waiters, and no waiter that arrived after the oldest priority waiter is admitted, so running scopes drain until it fits. A `host-build` reserves memory before it takes a build lane, and a slot run before it takes its emulator slot, so a run waiting for memory holds no lane or slot.

`XM1_HOST_MEMINFO` names a file read in place of `/proc/meminfo`, and `XM1_HOST_CGROUP_ROOT` a directory read in place of `/sys/fs/cgroup` for scope usage; the admission tests use them to simulate `MemTotal`, `MemAvailable` and admitted scopes' usage.

Launchers before this budget reserved RAM plus swap from a fixed 64 GiB budget at offsets 0..255 of the same file. Every held offset in that range, and every live `--reserve-legacy` record, counts in full against the RAM budget; held locks are never taken over. An old launcher still ignores the RAM budget, so stop new launches through older launchers before relying on it.

| Class | Concurrent scopes | Default RAM (reserved) | Default swap (not reserved) |
| --- | ---: | ---: | ---: |
| Build | 2 | 12 GiB | 8 GiB |
| Full-system verification | 4 | 8 GiB | 8 GiB |
| Native verification | 8 | 12 GiB | 8 GiB |

On Linux, both launchers require a working systemd user manager and refuse uncapped execution; on [macOS](#macos-host) they run uncapped. Scope records bind the unit name, InvocationID and original cgroup path/inode; a failed unit does not establish that its descendants exited. Nix daemon builders and commands outside these launchers are not charged to this budget, so it does not bound host-wide memory use. `repositories.bzl` limits each Nix action to one job and two cores; two admitted builds can request them concurrently. A privileged Nix daemon memory drop-in is not applied.

Override per-scope RAM with `XM1_HOST_BUILD_MEMORY_MAX`, `XM1_EMULATOR_MEMORY_MAX` or `XM1_NATIVE_MEMORY_MAX`; override swap with the corresponding `XM1_HOST_BUILD_SWAP_MAX`, `XM1_EMULATOR_SWAP_MAX` or `XM1_NATIVE_SWAP_MAX`. RAM must be positive and at most 32 GiB; swap may be zero through 32 GiB. Values are decimal byte counts with optional binary `K`, `M`, `G` or `T` suffixes. Invalid overrides are refused rather than clamped. `XM1_EMULATOR_SLOTS` selects 1..4 full-system slots and `XM1_NATIVE_SLOTS` 1..8 native slots. Each invocation acquires only among the first selected number of shared class slots; invocations selecting a larger count can still occupy higher slots. Equal settings of 1 serialize that class without changing its memory caps. Scope caps cover the admitted process tree; a Haskell `+RTS -M...` heap limit remains an independent, potentially lower limit.

Use separate output bases for concurrent builds; Bazel still serializes clients sharing one base. Older topic checkouts must use a qualified current launcher, but their emulator and native binaries retain their compiled policies. Setting a larger environment override on an older binary does not upgrade it. Adopt the current admission modules before launching new higher-cap scopes. Keep healthy existing cohorts running, preserve failed receipts and checkpoints, and retain each run's original scope provenance. Commands with an explicit smaller cap, including the frozen `menu-engine-qualify-bounded` 2 GiB contract, retain that cap until deliberately updated. New defaults do not relabel completed runs.

Stop new legacy launches before migration. `host-build --migrate-build-records` holds both kernel build-lane locks, refuses live or unknown predecessors and archives completed legacy metadata. `host-build --reserve-legacy UNIT.scope` protects an independently validated existing scope without restarting it; the per-InvocationID reservation survives helper death. Full-system locks use `full-*`, leaving historical `slot-*` records untouched.

To build and retain a launcher directly from a source-complete worker checkout without evaluating the main checkout or its devenv configuration, run the following from that worker checkout after the integration owner authorizes the cohesive build:

```sh
nix-build ./build-support/host-build.nix \
  --out-link "$PWD/private-data/scratch/HostAdmission/host-build-headroom"
readlink -f private-data/scratch/HostAdmission/host-build-headroom/bin/host-build
```

`host-build.nix` imports the pinned `build-support/nixpkgs.nix` and `ghc.nix` directly, compiles filtered `HostBuildRun.hs` and `Emulation/HostAdmission.hs` plus `host/FujiAF/StorageBudget.hs`, and produces `bin/host-build`. The out-link retains the resulting store output as a garbage-collection root; the resolved `/nix/store/.../bin/host-build` path freezes the executable's identity for validation and handoff. Invoke that qualified path from each worker's own working directory and environment with its usual output base. This build neither upgrades verification binaries nor qualifies the launcher by itself.

The initial acquisition can download pinned Bazel modules and Nix store paths. After acquisition, check that the module lock is current and rerun tests without Bazel repository downloads:

```sh
devenv shell -- host-build test --lockfile_mode=error --repository_disable_download --nocache_test_results //...
```

Concurrent agents each use their own output base; `.bazelrc` points every base at the same local disk cache, `~/.cache/bazel-disk/latent-image`, so an action built in one base is reused by the others. The cache holds build outputs of private-data inputs and stays on this machine. `.bazelrc` caps a Bazel JVM's heap at 2 GiB and stops a server, which only a plain `bazel` command outside `host-build` starts, after 10 idle minutes.

Bazel 7.6's native disk-cache garbage collector keeps this cache within 20 GiB and expires entries older than 14 days after one idle minute. These bounds apply to Bazel's action cache, not output bases, Cargo targets or research artifacts. An active build can temporarily exceed the cache bound.

Concurrent agents also work in separate git worktrees, so an edit in one never invalidates another agent's build or emulator run. `build-support/agent-worktree.sh NAME [BASE]` creates `../latent-image-worktrees/NAME` on branch `agent/NAME`, symlinks the checkout's ignored `private-data/` into it and prints the output base to use. The agent commits on its `agent/NAME` branch; the integration owner merges it. Once the branch is merged into the main work branch, the integration owner removes the worktree (`git worktree remove ../latent-image-worktrees/NAME`), deletes the branch and deletes `~/.cache/bazel/latent-image-NAME`.

Disable OMP's clone-first worktrees with `worktree.clone = false`. Clone-first also copies ignored research and build trees; reflinked copies retain old extents after their canonical files are deleted. Use the helper above for Git-only worktrees with shared private data, and commit shared source changes before branching.

```sh
devenv shell -- host-build test --jobs=2 --local_test_jobs=1 //emulation:native-sdk-tests //emulation:native-runner-tests
```

### Rust source boundaries

`rust_source_boundary_test` in `rust_source_boundary.bzl` checks a crate's Rust source without changing compiler inputs. Its `srcs` must include every Rust file under the manifest's `source_roots`; those roots are relative to the declaration and may be directories or individual files. The shared checker strips comments and literals, finds declared item extents, and refuses undeclared `unsafe`, assembly and linkage-attribute tokens before cfg selection.

An `unsafe-boundary.json` declares `source_roots`, `boundary_files`, `boundary_items` and `known_exceptions`. Every boundary or exception row has a nonempty `reason`. File rows name `path`; item rows add `kind` (`fn`, `impl`, `struct` or `macro`) and `name`. Items must identify exactly one definition. Known internal exceptions name `path` and the exact `lines` multiset of remaining unsafe/linkage tokens, repeating a line when it contains multiple tokens. Missing source files, stale items and changed exception sites fail. A declared exception records existing unsafe core code; it is not a boundary classification or compiler-level unsafe prohibition.

### Scratch expiry

Output under `private-data/scratch/` and `private-data/verify-candidate/` is disposable. The sweep uses one reference time (`--now` for tests, the current time otherwise) and one window of `N` days (`--max-age-days`), and applies these steps in order.

1. If `private-data/scratch/NO-EXPIRY` exists, change nothing and print the summary with `"stopped": true`.
2. Skip every direct child of `private-data/verify-candidate/` whose name starts with `baselines`.
3. Treat a direct child directory `private-data/scratch/NAME` as owned when any of these holds: local branch `agent/NAME` or `NAME` has a committer date within `N` days; a non-directory entry anywhere in its subtree has `max(mtime, ctime)` within `N` days; or `NAME/HOLD` is valid. Nothing in an owned directory expires by age, and each owned directory is counted in `owned_directories`.
4. In every task directory, owned or not, read each `runs/RUN/run.json` that has `schema_version` 1 and an `opener` of `exec` or `slot`. Remove that run's `work/` directory when the outcome is `passed`, or when it is `unjudged` and `closed_at` is more than `--work-age-hours` (default 48) before the reference. When the outcome is `open` and a non-blocking exclusive `flock` on `RUN/lock` succeeds, close the abandoned run under that lock by rewriting `run.json` atomically with `outcome` `unjudged` and `closed_at` at the reference, keeping every other field and the work; count it in `closed_abandoned_runs`, and a later pass removes its work `--work-age-hours` after that `closed_at`. Without `--apply` nothing is rewritten. Failed runs and untrusted records are left alone, and `run.json`, `lock` and `result/` are never touched. Removed work bytes are added to `expired_bytes` and removed runs are counted in `expired_work_runs`.
5. Compute pins from local branches that are not merged into `HEAD` and have a committer date within `N` days, and from the newest first-parent commit of `HEAD` older than `N` days (the grace commit). Entries of `build-support/scratch-keep.txt` at `HEAD`, at `refs/remotes/origin/main` when it exists, at the grace commit and at each such branch tip pin themselves and their subtree. Every match of `private-data/[A-Za-z0-9._@+/=-]+` in tracked files at those history refs, and in lines such a branch adds relative to its merge base with `HEAD`, is a citation. A citation pins an exact file at most 16 MiB, while a record in `docs/evidence.jsonl` with status `open` or label `hardware-observed` at those refs pins each of its `artifacts[].path` values regardless of size.
6. Outside owned directories, a non-directory entry expires when it is not pinned and `reference - max(mtime, ctime)` exceeds `N` days. A symlink is expired as a link and is never followed, and the sweep stays on each root's filesystem.
7. Removing a citation releases the file `N` days after the commit that removed it, because that commit becomes the grace commit once it is older than `N` days.

`NAME/HOLD` is a regular file with one `issue: <digits>` line and one `until: YYYY-MM-DD` line. It owns the directory while the reference time is before the end of the `until` day in UTC and before the file's mtime plus 30 days; a later `until` is clamped to the mtime plus 30 days. Writing a `HOLD` is how an idle task keeps its output.

`build-support/scratch-keep.txt` lists workspace-relative paths whose content tracked code reads as input, one per line with blank lines and `#` comments ignored.

Native test caches belong in `private-data/cache/native` and are bounded by `XM1_NATIVE_CACHE_MAX`.
Shared cache admission requires disjoint resolved cache and mutable batch roots, including directory aliases. The batch manifest and generated judgments must be ordinary files, not symbolic links; nested case references retain their within-workspace admission rule. Judgment publication replaces the destination entry rather than truncating an existing inode. The join qualifier admits its workspace before creating stage directories; cache-only and execution-based judgment use the same mutable-workspace check.

`//build-support:scratch-expiry` applies the contract. `--workspace` may be any absolute path to a checkout whose `private-data` is a real directory; it is canonicalised before use, so a symlinked path such as `/home/...` is accepted while a linked worktree's symlinked `private-data` is refused. Without `--apply` it changes nothing and reports what would go; with `--apply` it unlinks expired entries, removes directories left empty, bottom-up, never a sweep root, and closes abandoned runs. It prints one JSON object with file and byte counts, expired work runs, closed abandoned runs, owned and removed directories, and failures; a failed removal exits 1 and a usage error exits 2.

```sh
devenv shell -- host-build build --jobs=2 //build-support:scratch-expiry
tool="$(realpath bazel-bin/build-support/scratch-expiry)"
"$tool" --workspace "$(pwd -P)" --max-age-days 7
"$tool" --workspace "$(pwd -P)" --max-age-days 7 --apply
```

The checked-in `latent-image-scratch-expiry` user service and timer run the sweep daily with jitter, a 1 GiB heap cap, `Nice=19`, idle I/O and write access limited to the checkout's `private-data`. Install the built executable at `$HOME/.local/libexec/latent-image/scratch-expiry` and an environment file at `$HOME/.config/latent-image/scratch-expiry.env` whose `PATH` contains git. Install the units from the checkout root:

```sh
install -Dm0644 build-support/systemd/latent-image-scratch-expiry.service "$HOME/.config/systemd/user/latent-image-scratch-expiry.service"
install -Dm0644 build-support/systemd/latent-image-scratch-expiry.timer "$HOME/.config/systemd/user/latent-image-scratch-expiry.timer"
systemctl --user daemon-reload
systemctl --user start latent-image-scratch-expiry.service
systemctl --user enable --now latent-image-scratch-expiry.timer
```

Inspect `systemctl --user status latent-image-scratch-expiry.timer` for the next run and `journalctl --user -u latent-image-scratch-expiry.service` for the summary or failures. Disable future sweeps with `systemctl --user disable --now latent-image-scratch-expiry.timer`.

### Generated evidence records

`//build-support:evidence-record` writes selected records in `docs/evidence.jsonl` from `docs/evidence-recipes.json`, leaving other records' bytes unchanged. A recipe names its record, cited artifacts, named facts (`path`, a `pointer` array of object keys or zero-based array indices, and optional `operation: "length"`), claim/scope templates using `{{fact_name}}`, and a short `notes` field for interpretation and unmeasured limits. The required `firmware_sha256` fact supplies the record's firmware identity. Values are read from result JSON, never evaluated as commands. Run directories are inferred from cited paths; their `run.json` supplies commit, command, outcome, exit status, timestamps and elapsed seconds, and the newest close supplies `recorded_at`. An existing `result/verdict.json` is also included. Every cited artifact, inferred run metadata file and verdict receives a streaming SHA-256 digest. JSON inputs are limited to 16 MiB.

A text-only test summary can use `operation: "decimal-between"` with exact nonempty `prefix` and `suffix` strings; the prefix must occur once and the intervening value must be a nonnegative integer. This reads placement-check counts from the test's result log rather than transcribing them.

For a firmware-independent run, the required `firmware_sha256` fact must read an explicit JSON `null` and pin it with `"expected": null` in the recipe. A missing or unpinned null identity is rejected; do not attach an unrelated reference firmware digest to host-only evidence.

```sh
devenv shell -- host-build build //build-support:evidence-record
devenv shell -- run-output exec --label evidence-record -- systemd-run --user --scope -p MemoryMax=2G -p MemorySwapMax=0 bash -c 'uptime; exec bazel-bin/build-support/evidence-record write "$PWD" docs/evidence-recipes.json docs/evidence.jsonl replacement/README.md +RTS -M1500M -RTS'
devenv shell -- host-build test //tests:research-contracts //build-support:evidence-record-tests
```

Use `//tests:research-evidence-contracts` for record-only changes and host evidence/schema/citation checks without building linked firmware images. The full `//tests:research-contracts` suite requires both the evidence checks and the separate linked-artifact admission check; a passing evidence-only test is not linked-image qualification.

The optional final README argument refreshes each recipe's unique `<!-- evidence-record ID -->` / `<!-- /evidence-record ID -->` marker pair with the generated claim and scope. `check` performs the same generation without writing and fails on ledger or README drift, missing files, missing selectors, orphaned generated records/README blocks or duplicate recipe/record/fact names. The schema's `commands` field is regenerated as shell-quoted `run-output exec --label LABEL -- COMMAND...` invocations from the cited runs' original argument arrays. `check-available`, used by research-contracts, reports an entirely missing private artifact set as unavailable; a partially present set must regenerate successfully. Absence is not reproduction. Use strict `check` when accepting a record, and keep selectors and result artifacts together when extending the worked examples. Synthetic tests exercise input and committed-record drift, closed-run provenance, partial absence and README text.

### Run output

Run output goes in `private-data/scratch/NAME/runs/STAMP-LABEL/`, where NAME is the current branch without a leading `agent/` and with any other `/` replaced by `-`, STAMP is UTC `YYYYMMDDTHHMMSSZ` and LABEL matches `[A-Za-z0-9._-]+`. A run directory holds `run.json`, the `lock` its opener holds, `work/` for intermediates and `result/` for the verdict and the facts it rests on, at most 16 MiB.

devenv puts `run-output` on PATH, compiled from the sources of `//build-support:run-output` through `build-support/run-output.nix`. It takes no build lock.

`//build-support:run-output exec [--label LABEL] [--work-budget BYTES] -- COMMAND ARG...` opens a run, exports `XM1_RUN_DIR`, `XM1_RUN_WORK` and `XM1_RUN_RESULT` to COMMAND, runs it in its own process group and closes the run with its exit status. It forwards SIGTERM, SIGINT and SIGHUP to that group, closes the run `"failed"` with reason `"signal"` and exits 128 plus the signal number. Inside an existing run it only runs COMMAND. A run that exits 0 is `"passed"` and loses `work/`; a nonzero exit is `"failed"` and keeps `work/` while it is the newest failed run of its LABEL in this task; no exit status leaves it `"unjudged"` and keeps `work/`. `run.json` records the command, commit, work budget, exit status, outcome, reason and the count, total size and SHA-256 of every regular file under `work/`, and lists the files of at least 1 MiB individually.

`//build-support:run-output keep PATH...` moves intermediates that later runs reuse out of `$XM1_RUN_WORK` into `private-data/scratch/NAME/inputs/` under the same relative path. It refuses a path outside the work directory and never replaces an existing input.

`XM1_RUN_WORK_MAX`, or `--work-budget`, caps one run's `work/` at 20 GiB by default; `run-output` measures it every 60 seconds and terminates the process group over the cap, closing the run `"failed"` with reason `"work-budget"` and exiting 75. `XM1_TASK_OUTPUT_MAX` caps the allocated bytes of everything under `private-data/scratch/NAME` outside open runs at 10 GiB by default; over the cap, the oldest failed `work/` is removed, oldest first, and the run is refused when that is not enough. Both variables accept the same byte counts as `XM1_STORAGE_MIN_FREE`, and `XM1_TASK_MEASURE_SECONDS` sets how long the task measurement stays cached, 600 by default. A refusal names the task directory and `XM1_TASK_OUTPUT_MAX`, prints the measured bytes, the limit and the five largest children, exits 75 and creates no run directory; delete what no later run needs, move a reusable intermediate with `run-output keep`, or keep only the verdict and its digests in `result/`, then retry.

An emulator slot opens a run with opener `"slot"` and LABEL from `XM1_RUN_LABEL` or the program name when `XM1_RUN_DIR` is unset and the workspace resolves. The slot process holds the lock for its lifetime, so the run stays `"unjudged"`; the sweep removes its `work/` 48 hours after close. `XM1_RUN_POLL_MICROS` overrides the work measurement interval and is meant for the tests.

### Compiler-output maintenance

Build cleanup is restricted to positively identified compiler outputs under Cargo's guards; open or mapped candidates are retained. Source, application databases, generated imports, reports and input artifacts are never deletion targets, even inside a build directory.

`//build-support:storage-maintenance` provides explicit Cargo cache inventory, plan and apply operations. Inventory reads metadata, Cargo provenance and compiler headers without hashing application contents. Planning queues on Cargo's BSD `flock` guards and hashes only positively identified compiler artifacts and their success fingerprints. Apply queues on the guards, rechecks ownership, identities and approved contents, and skips missing, changed, open or mapped candidates. New files are outside the plan's deletion scope. Source trees and Git metadata, databases, imports, reports, firmware inputs, top-level executables, examples, unknown files and hardlinked files are retained. Test executables require an exact unit-hash match to a validated Cargo test fingerprint and an ELF header; an executable-looking filename alone is insufficient. Only success fingerprints associated with an artifact actually selected for removal are invalidated.

Content hashing advances SHA-256 state strictly with input chunks no larger than 1 MiB, sized down for small files. Snapshot paths and digests use packed text; metadata still scales with file count. Filenames that cannot be represented as Unicode are refused without publishing a plan. Add `+RTS -M2G -RTS` to bound the Haskell heap; the host-build scope separately limits total memory. Agents and applications may remain running. Cargo writes to affected profiles wait behind cleanup, and cleanup waits behind an existing Cargo writer.

```sh
target="$(realpath /path/to/cargo/target)"
plan="$PWD/private-data/scratch/reclaim/cargo-plan.json"
mkdir -p "$(dirname "$plan")"
devenv shell -- host-build run --jobs=2 //build-support:storage-maintenance -- inventory --cargo-target "$target" | jq
devenv shell -- host-build run --jobs=2 //build-support:storage-maintenance -- plan --cargo-target "$target" --output "$plan" +RTS -M2G -RTS
jq '[.bindings[] | .root as $root | .entries[] | select(.disposition != "Retain") | {root: $root, path, size, disposition}]' "$plan"
# Review the selected files; no application stop or manual agent pause is required.
devenv shell -- host-build run --jobs=2 //build-support:storage-maintenance -- apply --plan "$plan" +RTS -M2G -RTS
```

Repeat `--cargo-target` for additional explicit roots. Roots require Cargo markers, profile locks, `deps` and `.fingerprint` structures; selected compiler files require validated fingerprints. Symlinked roots, protected root paths and overlapping roots are refused. Inventory and manual plans refuse symlinks in scanned paths; automatic retention keeps unrelated symlinks without following them. Compiler discovery treats directories named `source`, `.git` or `private-data` as opaque retained trees. Their contents are not inspected for compiler provenance or hashed; whole-root retention sizing still walks their metadata. No command recursively deletes a target, worktree or research directory. `private-data`, `.git` and the Nix store cannot be managed roots.

Inventory reports `activeUsers` for context, not an idle prerequisite. Apply checks executables, mappings and open descriptors against individual deletion candidates before and after content validation. Working directories and `CARGO_TARGET_DIR` alone do not block cleanup. Ordinary invocations inspect the target owner's processes; privileged invocations inspect all visible userspace processes. Inaccessible processes still make apply refuse before removing files. Request an explicitly authorized privileged host inspection when ordinary permissions are insufficient. Do not run Bazel as root or hide existing consumers in a PID namespace to bypass inspection. The isolated tests create every root and consumer they manage.

Planning and apply acquire discovered `.cargo-lock`, `.cargo-build-lock` and `.cargo-artifact-lock` guards exclusively in sorted order. They wait for held guards rather than require a manual producer pause. If a profile's guards changed since planning, its candidates are retained. Lock-interoperability tests keep a writer's guard outside the cleanup probe's PID namespace and verify that cleanup queues until release. These namespace probes manage fresh synthetic fixtures only. Maintenance is for host-local target trees whose compiler writers honor Cargo's guards, not remote/shared caches or uncoordinated direct compiler writes.

Do not wrap cleanup in a project-wide source-generation lock or stop local services. Source capture and application-state writes may continue in retained paths; their changes do not invalidate approved compiler candidates. A rebuilt or otherwise changed candidate is skipped, and a later plan can include its new version.

Schema-3 plans and audits bind mtimes and coherent retention units rather than require a whole-tree snapshot. Apply writes `PLAN.audit.json` with its phase, exact removals, skipped paths and reasons, `deletionScopeVerified`, and measured available-space changes. `Complete` with `deletionScopeVerified=true` establishes that removals stayed within the revalidated compiler allowlist; it does not claim a byte-for-byte snapshot of concurrently changing protected data. `Applying` or `Interrupted` is not a completed cleanup. Inspect the audit before a retry. Schema-1/2 plans are refused; regenerate them against the current tree. Completed historical audits are unchanged. `recognizedBytes` is a logical size, not a promised physical saving on reflinked filesystems, and the measured filesystem delta includes concurrent activity.

The immediate availability delta is not a final reclamation measurement. Recheck `df` after cleanup; filesystems can defer reclamation, and concurrent activity can change the later result.

The shared Bazel action cache keeps its `.bazelrc` 20 GiB/14-day policy. `host-build` runs in batch mode, which does not execute Bazel's idle GC tasks. The checked-in [user service](systemd/latent-image-cache-gc.service) and [daily timer](systemd/latent-image-cache-gc.timer) start a separate non-batch server in `~/.cache/bazel/latent-image-gc`, run `build --nobuild //build-support:host`, and retain the service through the server's idle window. The service is capped at 2 GiB with no swap. No separate collector is built.

The units assume this checkout is at `~/Code/latent-image` and devenv is installed at `~/.nix-profile/bin/devenv`. Override `WorkingDirectory` or `ExecStart` with a user drop-in for other locations. Install from the checkout root:

```sh
mkdir -p "$HOME/.config/systemd/user"
ln -s "$PWD/build-support/systemd/latent-image-cache-gc.service" "$HOME/.config/systemd/user/"
ln -s "$PWD/build-support/systemd/latent-image-cache-gc.timer" "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
systemctl --user enable --now latent-image-cache-gc.timer
systemctl --user start latent-image-cache-gc.service
```

Inspect `systemctl --user status latent-image-cache-gc.timer` for the next run and `journalctl --user -u latent-image-cache-gc.service` for failures. This collects only Bazel's configured disk cache; it does not prune output bases, Cargo targets, Nix staging or research data. The policy is not a hard filesystem quota, and the cache can exceed its target between collections. A separate, disabled-by-default timer applies a reviewed selective retention policy to explicit Cargo roots; [selective Cargo retention](#selective-cargo-retention) covers its policy, privilege and installation.

### Nix store collection

The host's existing `nix-gc.timer` runs every six hours with up to one hour of jitter, under the reviewed standing policy. Its unchanged service command is `nix-collect-garbage --delete-older-than 30d`: expire profile generations older than 30 days, then collect unreferenced store paths using Nix's liveness checks. This is separate from the Bazel cache collector, Cargo retention and the read-only accounting timers. Unrooted SDKs and tools can be collected even when a report mentions them; no research-preservation roots are inferred from that mention.

Inspect `systemctl --user list-timers nix-gc.timer` and `journalctl --user -u nix-gc.service`. This policy deletes no project directories and schedules no filesystem balance. Btrfs block-group compaction remains a separately reviewed administrative operation; metadata selection also includes system block groups, and its filter limits are not a global count across all types.

### Selective Cargo retention

`//build-support:storage-maintenance` can also apply a reviewed retention policy to explicit Cargo targets, deleting whole fingerprint-owned units oldest first until a root returns under its target. This is not the Bazel cache collector above and not the ordinary inventory/plan/apply workflow: it never runs Bazel or `host-build`, never discovers roots from the filesystem, and does not broaden the ordinary binary/example deletion classes. A disabled-by-default [user service](systemd/latent-image-cargo-retention.service) and [six-hour timer](systemd/latent-image-cargo-retention.timer) run it after explicit policy approval.

`storage-maintenance retain --policy FILE` is a read-only metadata preview. `storage-maintenance retain --policy FILE --apply --approved-policy-sha256 HEX +RTS -M2G -RTS` deletes only when `HEX` is the SHA-256 of the policy bytes; a missing or different digest refuses before deletion. Below a root's budget the run hashes no artifacts, deletes nothing and writes no plan or audit. Artifact mtime is the age, not last use and not LRU. Above budget, the tool derives coherent units owned by one fingerprint and removes only complete eligible units, oldest first, until the projected lower target; a unit whose eligible member or control changes, becomes protected or becomes in use is retained whole. Recent, protected and in-use content can keep a root above target: the report says `TargetUnmet` and the tool does not escalate or loop. A contended Cargo guard returns `DeferredBusy` with no deletion. Shared ambiguous incremental state is outside the automatic artifact classes.

The reviewed policy fixes each explicit canonical `cargoTarget`, its `budgetBytes`, `targetBytes` and `minimumAgeSeconds` (`0 <= targetBytes < budgetBytes`), a nonempty `artifactClasses` subset of `LibraryUnits`, `CargoTestUnits` and `BuildScriptUnits`, and an `auditDirectory` outside every managed root. Production roots, classes, budgets, minimum ages and the timer interval are pending explicit owner approval; take them from the reviewed policy file and do not treat this document as approval.

Before a unit's first unlink, the tool checks its live bindings and parent deletion permissions under the managed root owner's credentials. Artifact and success-marker unlinks use those credentials; process inspection and auditing remain privileged. Compiler writers must honor Cargo's guards; shared filesystems and uncoordinated writers are unsupported. Unlinks are not transactional: an unexpected filesystem failure can leave partial approved removals and an interrupted checkpoint. The root-owned audit directory retains that checkpoint for review and one last-complete audit, not an unbounded per-timer history.

#### Installation and approval

Install the binary, policy, environment file and sudoers rule separately from enabling the timer. The service invokes the root-owned installed copy, never `bazel-bin`, and the installed copy's actual Nix loader and library store paths need a root-owned GC root; a copied ELF alone is not pinned.

The policy format is:

```json
{
  "policyVersion": 1,
  "roots": [{
    "cargoTarget": "/absolute/reviewed/target",
    "budgetBytes": 107374182400,
    "targetBytes": 85899345920,
    "minimumAgeSeconds": 86400
  }],
  "artifactClasses": ["LibraryUnits", "CargoTestUnits", "BuildScriptUnits"],
  "auditDirectory": "/var/lib/latent-image/cargo-retention"
}
```

Measure each root's protected working set before choosing budgets; these example values are not approval. `minimumAgeSeconds` must be positive. Run the metadata preview first. Approval of an earlier exact plan does not authorize this policy's future selections.

Build once with `devenv shell -- host-build build --jobs=2 //build-support:storage-maintenance //build-support/retention-qualification:normal-build-measure`. After owner confirmation, an administrator installs the reviewed executable at `/usr/local/libexec/latent-image/storage-maintenance` and the reviewed production policy at `/etc/latent-image/cargo-retention.json`. The directories and both files must be root-owned; use mode 0755 for the executable and 0644 for the policy. Do not point a privileged rule at a user-writable Bazel output, wrapper, policy or environment file.

Inspect `ldd` on the exact executable to be installed. Record each distinct loader/library `/nix/store/<basename>` and retain that list with the installation inputs. Pin those actual runtime roots with a root-owned prefix, for example `sudo -- /nix/var/nix/profiles/default/bin/nix-store --realise --add-root /var/lib/latent-image/cargo-retention-runtime/runtime --indirect ROOT1 ROOT2`. Multiple roots create `runtime`, `runtime-2` and subsequent links. Use the absolute administrator-owned Nix executable for the host. Do not retain an entire compiler or development shell just to keep these libraries alive. Refresh the reviewed runtime list when replacing the executable.

After explicit policy approval, compute its SHA-256 and create the root-owned mode-0644 `/etc/latent-image/cargo-retention.env` containing `CARGO_RETENTION_POLICY_SHA256=APPROVED_SHA256`. Use `sudo visudo -f /etc/sudoers.d/latent-image-cargo-retention` to install the following exact-command rule, replacing `OWNER` and `APPROVED_SHA256` with the owning account and literal 64-digit approved digest. No wildcard arguments:

```sudoers
Cmnd_Alias LATENT_IMAGE_CARGO_RETENTION = /usr/local/libexec/latent-image/storage-maintenance retain --policy /etc/latent-image/cargo-retention.json --apply --approved-policy-sha256 APPROVED_SHA256 +RTS -M2G -RTS
Defaults!LATENT_IMAGE_CARGO_RETENTION env_reset, secure_path="/usr/sbin:/usr/bin:/sbin:/bin"
OWNER ALL=(root) NOPASSWD: NOSETENV: LATENT_IMAGE_CARGO_RETENTION
```

A policy-byte change needs a new owner approval, environment digest and exact-command grant. Keep the timer disabled through qualification.

#### Normal-build qualification

Use a separately reviewed single-root policy at `/etc/latent-image/cargo-retention-qualification.json` for a supervised trial. Scope the exact privileged rule to that policy's path and digest, not the production two-root policy. The captured build starts a new session: do not rely on a tty-scoped `sudo -v` ticket. An explicitly approved fixed-command grant permits the qualifier's noninteractive invocation; remove the trial grant after the comparison.

The qualifier requires the ordinary Looklab source-capture wrapper and exactly its `CARGO_TARGET_DIR` in the trial policy. It verifies the schema-2 captured-input byte generation around each phase. The normal build includes all three WASM preparations and `cargo test --locked --workspace --features looklab-fit/synth --no-run --jobs 2`, not a narrow crate substitute. A failed prime attempts no deletion.

```sh
looklab=/absolute/reviewed/looklab
qualifier="$(realpath bazel-bin/build-support/retention-qualification/normal-build-measure)"
report="$PWD/private-data/scratch/reclaim/cargo-retention-qualification.json"
trial=/etc/latent-image/cargo-retention-qualification.json
approved_trial="$(sha256sum "$trial" | cut -d ' ' -f 1)"
env CARGO_BUILD_JOBS=2 systemd-run --user --scope --quiet \
  --unit=latent-image-retention-qualification -p MemoryMax=6G -p MemorySwapMax=0 \
  nix develop "$looklab" -c "$looklab/tools/build.sh" --origin "$looklab" --lane native --target-root "$looklab/target" -- \
  "$qualifier" qualify /usr/local/libexec/latent-image/storage-maintenance \
  "$trial" "$approved_trial" "$report"
```

Review filesystem availability before/immediately after retention and after the next normal build; the measurements include concurrent activity and deferred filesystem accounting. Wall time includes WASM preparation; `nativeFreshEvents` and `nativeCompiledEvents` describe only native Cargo messages. Acceptance requires actual eviction, no recreated removed path, zero native recompilation and a successful repeat with no further deletion. A below-budget no-op or busy repeat is not qualification. Do not manufacture ages on live artifacts. This matched comparison uses the normal source guard; the periodic retention service does not acquire a project-wide source-generation lock.

#### Activation

Only after successful live build-cost review and explicit standing approval, install the user units and enable the timer:

```sh
install -Dm0644 build-support/systemd/latent-image-cargo-retention.service "$HOME/.config/systemd/user/latent-image-cargo-retention.service"
install -Dm0644 build-support/systemd/latent-image-cargo-retention.timer "$HOME/.config/systemd/user/latent-image-cargo-retention.timer"
systemctl --user daemon-reload
systemctl --user enable --now latent-image-cargo-retention.timer
```

Inspect `systemctl --user status latent-image-cargo-retention.timer` and `journalctl --user -u latent-image-cargo-retention.service`. The timer has up to 30 minutes of jitter and can catch up a missed invocation. `TargetUnmet` is a retention result, not permission to delete protected files. Stop future automatic runs with `systemctl --user disable --now latent-image-cargo-retention.timer`; removing an active run's grant does not undo completed removals.

### Whole-host accounting and aggregate producer checks

`//build-support:storage-accounting` is a separate read-only checkpoint. It never invokes Cargo retention, garbage collection, sudo or deletion. `sample` records physical filesystem usage, Btrfs chunk capacity, directory allocation, aggregate producer budgets and coverage failures. Filesystem identities distinguish separate same-label mounts and coalesce Btrfs subvolume aliases. Keep filesystem-only and detailed samples in separate state directories.

```sh
devenv shell -- host-build build --jobs=2 //build-support:storage-accounting
tool="$(realpath bazel-bin/build-support/storage-accounting)"
config="$HOME/.config/latent-image/storage-accounting.json"
state="$HOME/.local/state/latent-image/storage-accounting"
"$tool" sample --config "$config" --state "$state/fast" --filesystem-only +RTS -M128M -RTS
"$tool" sample --config "$config" --state "$state/detailed" +RTS -M1G -RTS
"$tool" check --config "$config" --state "$state/detailed"
```

Each state directory retains only current and previous snapshots in atomic `accounting.json`, with a lock file and bounded temporary output. A configuration change resets growth compatibility. Directory growth includes newly created and removed paths only when scan depth and coverage prove the missing side was zero. Permission failures, disappeared paths, malformed output, timeouts and output bounds are coverage gaps, not zero bytes. A fatal filesystem-probe failure preserves the previous state. Stdout is a bounded JSON summary; detailed paths and issues remain in the private state file.

Physical filesystem deltas include writers outside configured producer paths. Directory allocation is not unique physical usage: hardlinks are deduplicated within each producer's union, while reflinks, compression and overlap between producers prevent summing their totals into a physical residual. Btrfs allocated-but-unused metadata capacity is separate from retained file growth. Short-window rates are net retained-use changes, not gross writes or forecasts with a guaranteed lifetime.

Configuration is schema-1 JSON. Paths must be absolute and normalized; root and producer identifiers must be unique. Declare separate scan roots at nested filesystem boundaries. Copy scopes count immediate directories matching a prefix, and require enough depth in the effective scan root to prove a count. Explicit paths and discovered copies share one producer byte budget. This example is illustrative, not deletion authority or the host's accepted Cargo-retention policy:

```json
{
  "accountingSchemaVersion": 1,
  "accountingScanRoots": [
    {"scanRootId": "projects", "scanRootPath": "/srv/projects", "scanDepth": 3}
  ],
  "accountingFilesystemPaths": ["/srv/projects"],
  "accountingReserveBytes": 107374182400,
  "accountingCommandTimeout": 900,
  "accountingMaximumAge": 7200,
  "accountingBudgets": [
    {
      "producerId": "project",
      "producerPaths": ["/srv/projects/project"],
      "producerByteBudget": 107374182400,
      "producerCopyScopes": [
        {"copyParent": "/srv/projects/copies", "copyNamePrefix": "project-"}
      ],
      "producerCopyBudget": 3
    }
  ]
}
```

`check` re-evaluates the detailed snapshot and probes live free space and each path's filesystem identity. Missing, stale, incompatible, incomplete or over-budget evidence refuses admission. Cached verdicts are not authority. `guard --config FILE --state DIR -- COMMAND ARGS...` executes the command only after a healthy check and preserves its exit status. These are admission checks, not quotas: active or unguarded writers can still consume space.

`host-build` also supports an opt-in aggregate check after acquiring its existing host lock. Set both `XM1_STORAGE_ACCOUNTING_CONFIG` and `XM1_STORAGE_ACCOUNTING_STATE`; optionally set `XM1_STORAGE_ACCOUNTING_TOOL`, otherwise it uses `$HOME/.local/libexec/latent-image/storage-accounting`. A failed check exits 75 before starting the build. Aggregate admission is not enabled by default; the live free-space reserve above is mandatory for the updated launcher.

The checked-in `latent-image-storage-sample` user service/timer samples physical usage every five minutes; `latent-image-storage-inventory` inventories directories hourly. They have separate state locks, memory/time limits and low I/O priority; the detailed service is limited to half a CPU. They inspect the real `/var/tmp`, not a private temporary namespace. User permissions still bound coverage.

Install the built executable at `$HOME/.local/libexec/latent-image/storage-accounting`, configuration at `$HOME/.config/latent-image/storage-accounting.json`, and an environment file at the same prefix with `.env` instead of `.json`. Set its `PATH` to the pinned GNU coreutils and btrfs-progs binary directories and `LC_ALL=C.UTF-8`. Create the state parent and `fast`, `detailed`, `runtime` subdirectories with mode 0700. Inspect `ldd` and pin the executable's actual Nix runtime packages plus those tool packages under the runtime directory with `nix-store --realise --add-root PREFIX --indirect PATH...`; do not pin research SDKs as part of this installation.

```sh
install -Dm0644 build-support/systemd/latent-image-storage-sample.service "$HOME/.config/systemd/user/latent-image-storage-sample.service"
install -Dm0644 build-support/systemd/latent-image-storage-sample.timer "$HOME/.config/systemd/user/latent-image-storage-sample.timer"
install -Dm0644 build-support/systemd/latent-image-storage-inventory.service "$HOME/.config/systemd/user/latent-image-storage-inventory.service"
install -Dm0644 build-support/systemd/latent-image-storage-inventory.timer "$HOME/.config/systemd/user/latent-image-storage-inventory.timer"
systemctl --user daemon-reload
systemctl --user start latent-image-storage-sample.service latent-image-storage-inventory.service
systemctl --user enable --now latent-image-storage-sample.timer latent-image-storage-inventory.timer
```

Inspect `systemctl --user list-timers 'latent-image-storage-*'`, `journalctl --user -u latent-image-storage-sample.service -u latent-image-storage-inventory.service`, and each state's `accounting.json`. Disable future samples with `systemctl --user disable --now latent-image-storage-sample.timer latent-image-storage-inventory.timer`. Neither observer timer grants deletion authority or changes Nix GC.

### Research-output admission and observer retention


Emulator-slot admission, new `verify-candidate` executions and native suite/case output creation require 100 GiB available on the output filesystem. `XM1_STORAGE_MIN_FREE` accepts a positive byte count with optional `K`, `M`, `G`, `T` or `KiB`/`MiB`/`GiB`/`TiB` suffix. A generic `//emulation:emulator-slot` wrapper checks the current workspace's `private-data` filesystem, or its working directory when none exists; set `XM1_STORAGE_PATH` to the actual output location when it differs. Offline receipt judging and help remain available below the reserve. This is admission control, not a quota or a monitor that terminates existing runs, and it does not cap another project's Cargo output.

Nix keeps an observer only while something roots it, and the out-links in a worktree's Bazel output base go with the worktree, so a cited receipt can outlive the binary that produced it. `build-support/store-roots.sh list|check|pin` covers the store paths the ledger cites: every store path in `docs/evidence.jsonl` and every store path whose `bin/` or `lib/` a ledger artifact of at most 1 GiB names. `pin` adds an indirect GC root for each one present at `private-data/store-roots/<store basename>`; `check` exits 1 while any present cited path has none; `missing` lines name paths already collected, which only a rebuild from their recorded source commit restores. Run `pin` when a record citing a new observer or bridge lands.

`//build-support:xm1-decomp` (`xm1-decomp.sh`, with the Haskell indexer `//build-support:xm1-decomp-index`) looks up, prints, counts and boundary-checks x70view's X-M1 1.50 decomp at a commit from committed refs only; [reports/xm1-decomp.md](../reports/xm1-decomp.md#helper) has its commands and `//tests:xm1-decomp` covers them.

Verification enters a capped scope, reserves its shared memory and then acquires its class lock, then re-executes a pinned copy of the running inode. Full-system and native classes use separate `full-*` and `native-*` POSIX locks under `~/.cache/xm1-emulator-slots/`; both consume the [shared budget above](#commands). The default wrapper selects full-system verification; `emulator-slot --native COMMAND ...` selects native verification. Full-system policy reads `XM1_EMULATOR_SLOTS` and `XM1_EMULATOR_MEMORY_MAX`; native policy reads `XM1_NATIVE_SLOTS` and `XM1_NATIVE_MEMORY_MAX`. Each is bounded by its class ceiling. Setting an emulator memory variable does not change a native cap. Route concurrency and a native suite's worker count are separate from admission. The default host budget is the four full-system slots, shared by all agents with `XM1_EMULATOR_SLOTS` unset; memory admission limits how many run at once. A process inside a slot is refused unless it is the admission owner or that owner's direct child carrying `XM1_ADMISSION_INHERIT=OWNER_PID:PURPOSE`; a granted child runs in the owner's cgroup, caps and slot without taking a slot of its own, one granted child runs at a time, and its own children are refused. Emulator commands outside the viewer also take admission through the wrapper:

```sh
devenv shell -- host-build run //emulation:emulator-slot -- sh -c 'cd RUNTIME && PYTHONPATH=native/python:. "$XM1_VIEWER_PYTHON" -m unittest native.tests.test_portable_checkpoint'
```

### Emulator speed measurements

`//build-support/emulator-speed:measure` runs the RAM-push bridge in cold, restored and resumed scenarios with GNU `time -v`, capturing `uptime` immediately before each scenario. It requires explicit bridge, run-document, ROM, DAT, adjustment NAND, checkpoint and new output paths. It saves each command, input stream, bridge stdout/stderr, timing and load beside the scenario's output. Cold uses `--fresh-boot`, restored sends only start/finish, and resumed restores then executes 40,000,000 idle instructions. `--resume-input FILE` replaces that last stream and copies it into the result directory. Measurements of two builds use identical explicit inputs and separate output directories.

```sh
devenv shell -- bazel build --jobs=2 //build-support/emulator-speed:measure
devenv shell -- env XM1_EMULATOR_SLOTS=1 bazel run --jobs=2 //emulation:emulator-slot -- \
  nix shell nixpkgs#time --command bazel-bin/build-support/emulator-speed/measure-bin \
  --bridge BRIDGE --run RUN_JSON --boot-rom ROM --installed-dat DAT \
  --adjustment-nand NAND --checkpoints PRIVATE_CHECKPOINT_ROOT --output NEW_PRIVATE_RESULT
```

The [emulator speed survey](../reports/emulator-speed.md) retains the original cold/restore reference and profile; the generic runner makes subsequent before/after pairs reproducible without that survey's private scratch inputs.

The C import uses Unicorn's `libunicorn.so.2` runtime name so Bazel's runtime symlinks satisfy its SONAME in both `bazel run` and sandboxed tests. No `LD_LIBRARY_PATH` override is required. Upstream Haskell rule helpers and the schema checker use Python internally; project-authored tools use Haskell/Rust, with C limited to necessary boundaries under [current principles](../docs/principles.md#implementation-and-build). JSON parsing uses the shared strict Haskell parser, including duplicate-key rejection, and canonical review bindings retain sorted ASCII JSON semantics.

The X-M1 viewer's locked `xm1-native.nix` build runs Rust unit checks before installing the native extension. The preserved Python checkpoint/profile integration suite separately exercises that extension's supported Python boundary and requires staged pinned ROM/DAT/unpacked fixtures. Those checks do not imply that retained Python orchestration or avoidable C host models have been migrated.

`unicorn-x70.nix` builds jitl's Unicorn fork from a pinned GitHub revision and source hash, ARM-only, for the viewer's `X70_UNICORN_LIBRARY` ([engine paths and measurements](../emulation/README.md#interactive-x-m1-firmware-viewer)). The Bazel `lab_unicorn` repository and the Python binding stay on stock nixpkgs Unicorn.

`fujimod.nix` builds jitl's FujiMod `fujimod-emulator` CLI from the public [skeet70/fujimod fork](https://github.com/skeet70/fujimod.git), revision `3d90035d7d8d651e126f89f94f30765506e6f53f`, matching `manifests/sources.json`. The recursive source pin includes vendored Unicorn revision `ba96845e5c8dcb650a66b07d6d6f0e48ca03440a`; `fujimod-unicorn-context-align.patch` remains applied. `fujimod-classified-watch.patch` adds `Board::memory_watch_begin_classified`: each physical range records only its listed access kinds (CPU read, write or fetch on either core, host or model-bus read or write), and the `Fixed` view policy makes a committed memory-decoding change or an unresolvable hooked CPU access a watch violation. The all-access `memory_watch_begin` keeps its behaviour and receipt shape. The patch changes the model store path, so the combined SDK and model need requalification before a run uses it. The build uses upstream's `Cargo.lock` and Rust 1.99.1 from a pinned rust-overlay. Bazel exposes it as the manual target `//build-support:fujimod-emulator` (repository `lab_fujimod`). Its check phase selects 443 distinct model tests through unfiltered top-level commands: all-feature `fujimod-emulator-exr2-codecs` (31), `fujimod-emulator` library tests (206), `fujimod-emulator-exr2-system` library tests (17), and the unfiltered `fujimod-emulator-cpu-unicorn` package (177 library tests, 10 `access_refusal` integration tests and 2 `nested_access_refusal` integration tests). The worker-drop test repeats itself in a one-test filtered subprocess; that repeat adds no distinct test. Node remains a check input for the existing JIT execution-gate tests. These are model checks, not native consumer qualification. It is a reference build: jitl has stated FujiMod will be AGPL, but the pinned commit has no licence file yet ([licensing item 7](../LICENSING.md#release-decisions)), and its catalog boot refuses `xm1-150`.

`fujimod-fetch-attribution.patch` adds the opt-in `Board::memory_watch_begin_with_fetch_attribution(classes, FetchAttribution::new(sources, fetch_ranges)?, limit, maps, views)` API. `CpuDataAttribution::Writes` and `ReadsAndWrites` select which monitored CPU data rows require attribution. `fetch_ranges` contains physical instruction-fetch spans with `CPU_FETCH` kinds, independent of the data-address classes. The constructor normalizes at most 64 spans; the watch supports at most two processors.

The opt-in watch caches one typed fetched-instruction observation per core. Unmatched fetches do not allocate JSON rows or consume the record bound. Ordinary classified site fetches remain complete. Opt-in CPU rows add `core_instructions`; selected data rows add the actual `latest_fetch` object with matching core, PC, global and core-local instruction coordinates, tick and byte order. A missing or stale fetch preserves the data row with `latest_fetch: null` and refuses the watch. Unavailable actual CPU progress also refuses. The `fetch_attribution` header names the selected `sources` and physical fetch `ranges`. Host and model-bus rows retain their fields; existing watch callers omit the new header and row fields. The scoped patch shares the byte-order and clock helpers.

`fujimod-passive-af-retention.patch` adds default-off `Board::memory_watch_begin_with_passive_fetch_attribution(protected_classes, attribution, protected_limit, maps, views, PassiveRetention::new(passive_classes, row_limit)?)`. It uses one installed classified watch and the original CPU, host and model-bus provenance paths. The new constructor bounds protected retention at 1,048,576 rows and passive retention at 65,536 rows, with at most 256 combined classes. Both subsets share append order; any access matching a protected class by source and byte overlap spends protected capacity only. Protected overflow still violates the watch and instruction guard. Existing constructors retain their failure behavior and serialized state shape.

Passive retention starts `Unarmed` and retains no passive-only rows until `Records::arm_passive_retention()`. `Records::stop_passive_retention(End | Refused)` stops only passive retention. A passive-only event beyond the passive bound latches `Stopped(CapacityExceeded)` without violating or admitting the protected observation. An active passive-only CPU capture failure or missing passive fetch provenance latches `Stopped(ProvenanceUnavailable)`; `Records::passive_retention_failure()` exposes a typed `PassiveCaptureRefusal` with a failure kind and original capture-error detail. Stop reasons are first-terminal, rearming is refused, and callers cannot forge recorder failures through the stop method. `Records::passive_retention_status()` returns typed `Disabled`, `Unarmed`, `Armed` or `Stopped(PassiveStopReason)`. Only the new constructor adds `passive_retention: {mode: "passive-class-retention-v1", status: {state, reason?}, protected_rows, passive_rows, row_limit, failure}` to state; the serialized states/reasons use kebab-case. This producer exposes no external mode parser. Consumers must reject missing or unknown modes/statuses and treat recorder failures as incomplete, never successful evidence.

`PassiveRetention::with_fetch_attribution(PassiveFetchAttribution::new(sources, ranges)?)` declares passive caching and data-row provenance separately from the original `FetchAttribution` ranges, sources and guards. Its fetch hooks validate passive provenance without entering the terminal guard dispatcher outside the original fetch-hook scope. Original and passive caches remain separate: a passive cached fetch cannot satisfy an original protected data-provenance requirement. When optional passive provenance is unavailable, protected rows retain their canonical original fields rather than acquiring null passive fetch metadata; the typed AF failure remains visible separately. State exposes the passive declaration under `passive_fetch_attribution`; the original `fetch_attribution` header is unchanged.

Unarmed and stopped passive-only CPU data events are skipped before TCM, preimage and attribution capture. Active passive-only capture errors stop AF retention without refusing the instruction or protected watch. Cache-only fetch errors clear the passive cache and stop retention only while armed. Every protected overlap keeps its original capture and terminal validation; extra passive provenance can mark AF incomplete without adding a protected failure. Unresolved accesses inside the original source-specific read/write hook padding keep their original fixed-view terminal failure. Arming and stopping neither replace the observer nor install/remove hooks. Source controls cover legacy and independent capacity failures, merged order, overlapping classes, prearm/end/refusal filtering, TCM data captures, cache-only TCM and unbacked fetches, missing passive provenance, unchanged original guard and padded data-hook scopes, mandatory original fetch validation, invalid limits and forged recorder-failure stops. They are package test sources, not a qualification result.

The passive patch is based on the pinned source after every preceding patch in the current `fujimod.nix` list, including observation context, backing-read tests and owned NAND pages. Its preamble records the selected baseline file hashes. Source staging copies only observation implementation and board test sources, not the engine tree, vendored Unicorn or compiler artifacts. It introduces no dependencies, revision change or runtime/toolchain upgrade; independent source review precedes any host release or final integrator test run.

`fujimod-preservation-evidence.patch` adds opt-in `Hook::Preservation` and `Board::preservation_evidence_begin` / `ObservationContext::preservation_evidence_begin`. The R-profile owner thread captures native pre/post state for the selected original A32 PUSH (`e92d4ff0`), including full registers/status, inactive SVC/IRQ bank fields and all nine committed saved words. It does not inspect banks by changing CPSR. Native execution identity is distinct from the pre-instruction entry identity; receipts retain the observed entry and its stopped-entry resume lineage. PC, entered count and `Stopped` are not retirement certificates.

Post-effect packets wait in a fixed32-entry queue until successful settlement and completed-store publication. Faults, restarts, incomplete frames, source changes and exhausted capacity refuse certification. Exception entry is captured before the first architectural mutation; source-bound SPSR writes and balanced exception returns carry the actual native status argument/mask and full state. Exception nesting is bounded at8. Direct cores and serialized Exact workers are supported; an observed worker cannot change to Interactive policy while subscribed. Pure-data worker packets neither park a nonexistent native run nor request register/progress readback, and callback CPU reentry or budget changes are refused.

Stopped-worker effectful RPCs carry preservation packets on their serviced response channel before the completion result. Removing a watch or restoring a snapshot during an open IRQ delivers its invalidation instead of waiting on the run-event dispatcher. Immutable snapshot export has a separate read-only message. Callback failure returns an error; owner-side preservation dispatch refuses CPU reentry, register inspection and budget changes.

Stopped-entry lineage belongs only to selected instruction points. The next eligible run admits it once against its requested start and full entry status; intervening execution and public state/source/mapping mutations expire it. Consuming a backing code invalidation expires overlapping lineage on its affected core, including eager external-write drains before the next run; restoring the original bytes cannot restore the old identity. Explicit public code invalidation uses the same path. Failed runs clear pending capture, entering/exception IDs and lineage even without a pending instruction slot. The native retry callback invalidates before settlement/publication; a consumed retry flag cannot leave an old exception chain usable. Successful bounded IRQ slices retain their balanced evidence.

The observer is off unless subscribed. It adds no all-PC hook, block split, run-quantum adjustment, clock change or IRQ-delivery decision. Existing production full-status guards remain unchanged. `preservation::shadow::Shadow` checks full original-PUSH effects, independently predicts the authenticated stock SVC-bank `SPSR_fc` restoration from pre-entry/banked state, and retains a separate one-use late register/status/frame/context check. Retirement or a shadow pass cannot mark the production frame Running or admit a handoff. Unmodeled instruction/exception spans remain strict.

Inactive SVC/IRQ SP/LR and the complete returned state are predicted from independent entry state plus the authenticated stock bank-transfer prefix. They cannot inherit an observed status-write or return baseline. The source-shaped prefix fixes IRQ SP at `0xd3`, saves seven words on SVC SP and preserves the independently derived IRQ return LR. The separate late permit still compares full GPR/CPSR/frame/task/publication context.

The Menu diagnostic opts in with `XM1_MODAL_PRESERVATION_SHADOW_PLAN=FILE`: a bounded JSON object containing `core`, architectural IRQ `vector`, authenticated `bank_transfer`, `status`, `returning`, and optional `adapter` (`board` or `context`). The installed-lifetime request authenticates the complete bank-transfer and return prefixes against its existing16 immutable loader source spans; no extra source PC hooks are installed. The architectural vector is checked against the native exception packet and is not inferred from the bank-transfer code address. The typed request and checkpoint begin report bind the canonical plan. Task/publication sampling for the shadow is separate from the Snapshot passed to the production Monitor. Reports retain at most16 raw native packets and the first successfully checked IRQ window; diagnostic success does not imply value-cutover acceptance.

Build `//emulation:preservation-control` and `//emulation:emulator-slot` through `host-build`, then execute the control through `run-output exec` and the canonical slot wrapper. Its synthetic ARM/Board fixture exercises direct/worker × Board/ObservationContext delivery, real status/bank corruptions, actual faulted retirement and malformed evidence. Enabled/disabled comparisons cover complete architectural/Board fingerprints, RAM, clocks, a future timer, queued in-flight work and its eventual completion—not only final PC. These controls establish a bounded host observation path, not camera task ownership, full-system Menu qualification or hardware behavior.

The same executable accepts `--lifecycle CASE direct|worker board|context` for removal/restore during an open IRQ, intervening-run/mapping/source-write lineage expiry, immediate resume, faulted IRQ continuation, native retry, bounded successful slices and partial-store failure; `--bank-controls` exercises coordinated inactive-bank corruptions. `lineage-physical-write` changes PUSH to NOP and back through public `Board::write_physical`, retaining actual bytes, entry identities, native packets and the real shadow judgment; immediate resume must remain accepted without mutation. Bound each child explicitly while holding the canonical lease. The retry control uses standalone CPU requests, an existing completed-store observer and a code alias inside a100-instruction ceiling; it neither changes the Board's fixed quantum nor runs firmware. Partial-store evidence requires six committed saved words followed by a real native fault and no retirement certificate. Native controls and actual-artifact Menu IRQ coverage remain separate.

`--production-certificate-controls` passes the retained actual Menu IRQ packet through the exact `ProductionWrapper` and `Monitor` consumer. It requires one issued/consumed certificate and refuses missing, duplicate, reordered, early, late, wrong task/kernel/frame/publication/route, outside-shadow, nested-frame, return-order and repeated-consumption cases. This is a host mechanism control over retained evidence, not fresh full-system production proof, value qualification or camera evidence.

`E-FETCH-ATTRIBUTION-HOST-150` records 380 distinct model checks and 216 default SDK checks, including all six public attribution regressions. The first SDK attempt fails in alias-fixture graph creation because an existing decoder alternative has no RAM backing; enlarging that fixture's backing fixes it without changing the SDK mechanism. The corrected package passes. The mechanically rebased scoped-watch and readback variants are not built or run by that qualification.

The same patch defines opt-in `Board::instruction_points_begin_mutable(core, addresses)` and `InstructionPoints::replace_addresses`. A mutable set retains its installed all-instruction hook while replacing at most 4,096 even addresses. Install it before any watch whose stopped-fetch interpretation depends on point-before-watch ordering. Replacing membership neither restarts the watch nor resets its journal, counters or record cap. Removing the stopped address clears its resume marker; re-adding it must stop on its first returning occurrence. The existing fixed-point API and default watch wire are unchanged. The source-reviewed root observer uses this only for runtime-known IRQ resume PCs after installing the complete fixed source-derived site superset; its new regressions are not yet exercised.

`fujimod-composite-cpu.patch` adds opt-in mutation admission to the R-profile core. A `Hook::Mutation` callback sees each `CpuMutation` after validation and before its first effect: host and guest TCM writes on both banks, direct maps, MMIO maps, unmaps, protects, live restores, execution-policy changes and public `Cpu::write_memory`. Returning false refuses the transaction through the existing error. Normalized TCM no-ops and read-only inspection emit nothing. At most 16 observers install per core; dispatch does not allocate, refuses reentrant mutations and hook changes, and keeps the first refusal for enclosing transactions. Other backends refuse registration. Uncovered: coprocessor writes other than the TCM region registers, `write_register`, writes through backing pointers, and Unicorn's own map checks, which run after admission.

`fujimod-composite-watch.patch` adds `Board::memory_guard_attach(&mut MemoryWatch, CompositeGuardConfig)`, which attaches a composite write and mapping guard to the current classified watch while paused, without changing its records, classes, fetch cache, bounds or wire. Every CPU, per-core host, physical host and model-bus source needs an explicit `SourcePolicy` of allow ranges, whose union must cover the whole access, and forbid ranges, which reject any overlap, over physical spans and per-core TCM banks. A CPU source may add up to 64 `PcPartition`s, each a set of instruction spans with its own destinations; spans of one source's partitions must be disjoint (`PartitionOverlap`), and a write from a PC outside every partition uses the source default. Span lookup and allow/forbid matching are binary searches over lists sorted at attach; one configuration holds at most 512 partition spans and 1,024 ranges. A denied guest write names the partition whose policy denied it, and `GuardStatusToken::partition_checks(core)` counts the guest writes checked under each partition. Guest writes are checked on every address independent of the classified ranges and of log exhaustion; a denied guest write is refused when the core can refuse the access and otherwise reported with outcome `Attempted` with the core stopped, and the write may have happened. Bulk host and model-bus writes are checked for the whole transfer before the first copy.

`CompositeGuardConfig::declared` lists at most 16 `DeclaredMutation`s, each admitted once. `TcmRegion { core, bank, previous, next, writer }` admits a guest TCM region register write on that core whose normalized previous and next values match, made in A32 state by an `MCR p15,0,Rt,c9,c1,{0,1}` for that bank at `writer` (the guard reads PC minus 4 at the deferred apply and checks the word there). `DecoderCommit { decoder, previous, next, core, writer }` admits a memory decoder commit whose selection a guest store at `writer` on `core` made; `Board::access` records the store's PC for the duration of the MMIO access, so a device or host selection has no writer and never matches. While an admitted commit is open, each core's `ReplacePhysical` must be one not yet replaced processor map of the declared choice. Per register and per decoder the declarations must form one chain from the value read at attach (`DeclarationChain`); a declared commit on a fixed-view watch refuses (`FixedViewsWithDeclaredCommit`). After an admitted TCM write the guard moves that core's pinned window to the new value; after a commit closes it rebuilds every core's pinned views from the graph maps with the selected choices substituted. Every other mapping, TCM, decoder (including DMA-only choices), restore and execution-policy transaction is refused before its first effect, and the fault names a `MutationRefusal` (`Undeclared`, `Mismatch { declaration, field }`, `Consumed`, `WriterUnresolved`, `HostOrigin`, `UnexpectedMapping`, `CommitIncomplete`). `GuardStatusToken::report()` returns `GuardReport { status, first_fault, write_checks, mutation_attempts, mutations_admitted }` with a sticky typed first fault, and `declared()` lists each declaration with the core and instruction count of its admission. While a guard is attached, new watches refuse; ending the watch ends the guard. A teardown that cannot remove a hook keeps its callback context and sets a board latch that refuses further execution. The patch also gives `MemoryWatch` and `InstructionPoints` hook removal on drop, ownership-checked end, and a paused-board requirement for `replace_addresses`.

The same patch adds `Board::mutation_journal_begin(limit)` and `mutation_journal_end`, which record every CPU and board mutation transaction (at most 4,096 rows, refusing when exceeded) while admitting it: offering core, mutation, PC and CPSR at dispatch, instruction count, and the writer the guard would derive (PC minus 4 for an A32 guest TCM write, the selecting store for a decoder commit). A journal and a guard cannot be active together.

`E-TRACE-POINTS-OPT-IN-HOST-150` records the passing default SDK, default adapter and scoped package checks of the single owned-PC policy. The per-piece partitions and declared mutations above replace that policy and are armed by `//emulation:composed-startup`; their requalification is pending.

`fujimod-fetch-attribution.patch` adds the opt-in `Board::memory_watch_begin_with_fetch_attribution(classes, FetchAttribution::new(sources, fetch_ranges)?, limit, maps, views)` API. `CpuDataAttribution::Writes` and `ReadsAndWrites` select which monitored CPU data rows require attribution. `fetch_ranges` contains physical instruction-fetch spans with `CPU_FETCH` kinds, independent of the data-address classes. The constructor normalizes at most64 spans; the watch supports at most two processors.

The opt-in watch caches one typed fetched-instruction observation per core. Unmatched fetches do not allocate JSON rows or consume the record bound. Ordinary classified site fetches remain complete. Opt-in CPU rows add `core_instructions`; selected data rows add the actual `latest_fetch` object with matching core, PC, global and core-local instruction coordinates, tick and byte order. A missing or stale fetch preserves the data row with `latest_fetch: null` and refuses the watch. Unavailable actual CPU progress also refuses. The `fetch_attribution` header names the selected `sources` and physical fetch `ranges`. Host and model-bus rows retain their fields; existing watch callers omit the new header and row fields. The scoped patch shares the byte-order and clock helpers.

`fujimod-enable-readback.nix` is `fujimod.nix` with `fujimod-enable-readback.patch` added through `extraPatches`; the default build passes none and is unchanged. The patch adds image-input `options.enable_readback`: `identity` (the absent-key default) reads `0x38c` as stored, and `exchanged_source_bits` exchanges bits 1 and 9 on guest reads. Stores and clock gates use the stored word under both. The separate `options.clock.primary_gate` choice defaults to `shared_bit16`; explicit `source_bit0` removes the stored bit-16 prerequisite only for source0, preserving the common gates and every source1 prerequisite. These are emulation hypotheses for X-M1 1.50, unobserved on hardware ([IRQ41 stop in physical-1](../emulation/README.md#irq41-stop-in-physical-1)).

The check phase adds the image-input crate's library tests: `nix-build build-support/fujimod-enable-readback.nix --max-jobs 1 --cores 2`. `fujimod-xm1-enable-readback.nix` builds the SDK against that model with the crate's `Cargo.lock`. No Bazel target selects either. Schema-2 sensor fixtures select readback; schema 3 additionally selects the primary gate ([synthetic sensor source](../emulation/README.md#synthetic-sensor-source-on-fujimod)). Schema-1/2 derivations and the default model remain unchanged. Changing the bridge or run document creates a distinct checkpoint identity; an earlier cohort's checkpoint is not reusable.

`fujimod-timer-upcount.patch` is part of the default stack in `fujimod.nix`, applied after the composite patches, so every SDK and variant built from `fujimod.nix` uses it. It changes only what a read of the kernel counter `0xfff91000` returns in control mode `0x23`: `reload - remaining` (rising through the period) instead of the remaining count, as X-M1 console captures show (`E-XM1-TIMER-IRQ-LAWS-150`). Expiry ticks, line-32 delivery, mode `0x63`, the channels and the checkpoint state are unchanged; the counter range `0..reload-1` and the first-period phase after a running reload write are declared assumptions. The check phase adds the `fujimod-emulator-exr2-system` library tests, including a rendering of the stock µs busy-wait `0x723ffc`. Evidence recorded before the cutover describes the down-counting model and is re-recorded only as each item next comes up ([adoption](../reports/xm1-timer-upcount-adoption.md), `E-TIMER-UPCOUNT-DEFAULT-150`).

`fujimod-wifi-unanswered-cmd53.patch` is also in the default stack, after the timer patch. With the Wi-Fi module in protocol `enumeration` (the X-M1 run document), a CMD53 byte-mode DMA transfer of four bytes to function 1 (`0x353a0001` write or `0x353a0011` read, block size 4, block count 0) in the Transfer state no longer stops the machine: after `transfer_ticks` the host sets error status bit 0 (command timeout) and normal status bit 15, returns a zero response and moves no data. Block, PIO and other CMD53 forms still refuse. This is a declared assumption: no X-M1 capture records the module's answers, so the model gives the narrowest outcome the firmware's driver handles; the driver masks every CMD53 failure and then fails its module reset poll ([audit](../reports/emulator-device-fidelity-audit.md), `E-WIFI-CMD53-UNANSWERED-150`). The check phase adds the `fujimod-emulator-exr2-storage` library tests, which cover it.

`fujimod-rprofile-byte-exclusives.patch` follows the Wi-Fi patch in the default stack. The R-profile Unicorn core executes `LDREXB`/`STREXB` and `LDREXH`/`STREXH` (A32 and T32) through the same software path as word exclusives: the shared monitor records a reservation of the access width at the canonical physical address, a store succeeds only against a reservation of the same address and width and writes nothing otherwise, a successful store reports to the same memory observers, and halfwords follow the CPSR E bit. A halfword at an odd address refuses as an unaligned exclusive; `LDREXD`/`STREXD` still refuse (#157). Its regressions run in the default emulator library check, and `experiments/byte_exclusives` exercises it in a guest.

`fujimod-lz-masked-completion.patch` precedes the output-clock patch in the default stack. An LZ or MOVRSZ completion whose start route (the one core with physical IRQ `0x45` enabled when the job started) has that enable clear at completion pulses the start core anyway; the interrupt controller latches the line pending and delivers it once the enable returns. A completion that finds the line enabled on the other core still refuses. The law is source-inferred, not measured: the controller model latches pending independent of enable, and exact x70view `kernel_disable_irq` clears the line's pending bits after removing its enable (`E-FUJIMOD-LZ-ENABLE-WINDOW-150`). Its regression runs in the default `fujimod-emulator-exr2-codecs` check.

`fujimod-output-clock.patch` follows the LZ patch. The output banks take each armed frame's transfer delay from the pair's shared clock, which starts as the run document's `options.clock`, and `OutputChannel::set_fixed_clock` changes that shared clock; without a call, delays equal the unpatched model's. The bridge's `output-clock` request and the trajectory step field `output_clock_ticks` call it as a route-relative scenario input (E-MENU-VALUE-CHANGED-SELECTION-150).

`fujimod-rprofile-substitution.patch` follows the output-clock patch. It adds `Cpu::rprofile_substitution`, off at construction and not carried by snapshots. While it is on, a privileged A32 `MRC p15, 0, Rt, c0, c0, {0,4,5}` (MIDR, MPUIR, MPIDR) reads `0x5a5a0000 | opc2`, PMSELR and PMXEVTYPER are storage and PMXEVCNTR reads 0; User mode and every other register keep the ordinary path. None of these values is a Cortex-R4F value. Its regressions run in the default `fujimod-emulator-cpu-unicorn` check. Only the adapter's `r4f::Guard` turns it on, when `XM1_R4F_SUBSTITUTION=1`.

`fujimod-lz-diagnostics.patch` follows the R-profile substitution patch. The clock-control model publishes its register words (`clock::Clocks::words`), and the LZ engine gains two session controls that are off at construction and absent from its saved state. `Decompressor::set_clock_gate` refuses every `0xfff43000` register read or write while the named clock word lacks the named enable bits, stopping the machine with the register, the PC and the clock word in the reason. `Decompressor::set_withheld_destination` leaves a method-4 job programmed with that destination pending with no deadline until a reset clears it. The RAM-push bridge sets them from `--lz-clock-gate` (clock `0x29`: word `0xfff88030`, mask 4) and `--lz-withhold-destination 0xADDR`, which `//emulation:xm1-viewer` forwards, before the session's first instruction; its start record carries `lz_diagnostics`. Both regressions run in the default `fujimod-emulator-exr2-codecs` check. The gate is a check, not a hardware law: what silicon does with an access to the gated engine is unmeasured ([B3R hang analysis](../reports/emulator-device-fidelity-audit.md)).

`fujimod-frame-edge-completion.patch` follows the code-tracker port and is last. For the output banks and the statistics block, a transfer that has completed no longer blocks the next live-frame edge, acknowledged or not; only an unfinished transfer refuses an edge. The output banks keep each bank's completion status apart from the next transfer until `0xd4 = 1` or a stop; the statistics handshake stays strict on the record it acknowledges while the next accumulation runs, and a record completing during the last confirmation reads waits for that handshake to end. A completion while the previous one is unacknowledged stops the run as an unsupported overrun. Each node counts latched, refused and completed edges for the session, outside saved state, and the bridge prints them in census and RAM-push summaries. Its regressions run in the added `fujimod-emulator-exr2-isp-output` and `fujimod-emulator-exr2-isp-statistics` library checks. The output cadence is observed: on body B, stock at idle completes one output per input frame (E-BODY-B-LIVE-VIEW-POOL-150). The statistics cadence stays a declared assumption until C1's Root count supplies it, and the run document's 400,000-tick input period is not the body's under those conditions (about 10 fps), which the binding pass's scenario will carry; see the patch header and the [emulator README](../emulation/README.md#on-fujimods-runtime).

Upstream fixes surveyed for the same bump and not taken: b0501d996, 31fb7a0cf, 5b3ba5e5f, 2d7048cf7, 1a92977f5, 872e14a05 and aa343532b are justified only by other bodies; e84ffc5a6 and Unicorn 333f628d have no X-M1 trigger; 662885b57 is diagnostic only. Moving the pin itself is deferred: 17 of our 18 patches conflict with upstream main, which also makes Dynarmic the default backend. The stale watch PC, ISP raster state across restores and the X-M1 lens remain on the tooling issue (#97).

`fujimod-translation-admission.patch` follows the byte-exclusive patch in the default stack. It adds `Hook::TranslationAdmission` to the R-profile backend and worker transport. The callback receives the aligned instruction address, instruction word and Thumb flag during translation, and false refuses execution. Installing or removing admission invalidates existing translations. The existing shared code-write tracking invalidates translated RAM, including writes through aliases or another core. A failed run discards translations before a retry. Thumb translation uses bit 0 of the private Unicorn filter address to carry its instruction-set flag. Admission observers do not enter the per-entry block/instruction observer indexes and do not veto exact-loop acceleration.

The adapter's `r4f::Guard` uses translation admission on every core, without a block-entry cache. ISA exclusions are checked before generated code executes. Enabled MPU regions 12-15 remain a post-window refusal; region state is checked on every scan, including repeated execution of an already translated CP15 write. The synthetic `r4f_guard` integration controls cover both cores, initial ISA exclusions, Thumb CP15 reads, host and guest rewrites of admitted RAM, MPU refusal and exact-loop acceleration. With `XM1_R4F_SUBSTITUTION=1` in its environment, a staged run in the RAM-push bridge admits A32 reads of MIDR, MPUIR and MPIDR, turns on engine substitution on every core, and adds `r4f_substitution`, the declared values, to its start record, which the e2e receipt keeps as `emulator_start`. Any other staged run refuses to start while the variable is set, and any value other than `1` refuses everywhere; unset, the guard refuses those reads as before. Only the timer-sampler e2e sets it ([report](../reports/timer-sampler.md)).

`fujimod-code-tracker-invalidation.patch` follows the LZ diagnostics patch: a hand port of upstream FujiMod d9e71322f, which the pin predates, to the pin's R-profile tracker (`rprofile/memory.rs`); a pin move past d9e71322f drops it. At the pin a write to translated RAM code flagged its page invalid until every processor mapping the page had flushed, and later writes to a flagged page were skipped. A processor that maps the page but does not run keeps its invalidation queued, so code the running processor translated there again was not invalidated by later stores or host writes and the replaced code kept running. The port decides from the page's code bits alone and deduplicates queued invalidations per processor and page. Upstream's regressions, ported to the Cortex-R5F core (in-place rewrite at page zero and above; three rewrites while a non-running peer maps the page), run in the default `fujimod-emulator-cpu-unicorn` check; the peer case fails at the pin without the port. Qualified as a probe: old pin vs old pin + this port gave identical instruction counts, device stores and trace decode on nine rows (stock on the six v3 single routes and the one-boot session; base and C1 on the session, including the full RAM at finish and C1's attach checkpoint taken after the bank rewrote stock code); the ported second-core test fails on the old pin. So stale translated code has not run in our evidence on these routes. Runs, old/new: stock idle 20261210T154700Z/20261210T163359Z, held idle 20261210T160554Z/20261210T163443Z, PLAY 20261210T160643Z/20261210T163531Z, half-press 20261210T160732Z/20261210T163621Z, MENU 20261210T160819Z/20261210T163708Z, power-off 20261210T160907Z/20261210T163754Z, session 20261210T160953Z/20261210T163839Z; base session 20261210T161505Z/20261210T164349Z; C1 session 20261210T162022Z/20261210T164905Z (labels `tq-old-*`/`tq-new-*`).

`fujimod-scoped-watch.nix` is `fujimod.nix` with `fujimod-scoped-watch.patch` added through `extraPatches`, after the composite patches it requires. The patch adds `Board::memory_watch_begin_scoped`, a fixed-view watch under Exact execution that keeps the classified watch's logged rows and adds per-core write/read Allow or Forbid and fetch Forbid confinement over physical spans and TCM bank offsets, aligned word-read counters with exact zero and nonzero counts and at most 64 head and tail samples, and per-word zero-store coverage. Each hooked access is either inside a TCM window snapshotted at begin or resolved through the decoder and given maps; a straddled TCM edge or an unresolved address is a fault. A TCM region register that differs from the begin snapshot is a fault at that core's next hooked access; a change undone before any hooked access is not observed. It refuses to start beside a preservation observation or any legacy memory watch not yet ended, including one a later watch replaced, and while it is active legacy watches, preservation and keyframe capture or restore refuse. A legacy watch can be ended only on the board that began it. Its regressions run in the default emulator library check: `nix-build build-support/fujimod-scoped-watch.nix --max-jobs 1 --cores 2`. `fujimod-xm1-scoped-watch.nix` builds the SDK against it with the crate's `scoped-watch` feature, which compiles the schema4 loader-prefix and schema5 composed-startup observers, and the crate's `Cargo.lock`: `nix-build build-support/fujimod-xm1-scoped-watch.nix --max-jobs 1 --cores 2`. No Bazel target or run document selects either.

The scoped patch is mechanically rebased over the default passive-retention patch. Its original confinement, capacity failure and lifecycle rules remain in place. Scoped watches have passive retention disabled and omit the passive header; the two constructors refuse concurrent installation in either order, including after passive retention stops but its protected watch remains installed. A source control exercises both refusals and preservation of the still-active observer. This rebase is not a scoped SDK build or runtime qualification.

`fujimod-xm1.nix` builds `emulation/fujimod-xm1` against the engine passed as `fujimod` (default `fujimod.nix`), whose source is placed beside the crate at `../fujimod`, with the crate's own `Cargo.lock` (FujiMod's lock pruned to the crate's closure), the engine's Rust 1.99.1 toolchain and crane 0.24.0, pinned by commit. Its `deps` derivation (crane `buildDepsOnly`) compiles every dependency, including FujiMod's path crates and their vendored Unicorn, against a copy of the crate whose sources crane replaces with stubs, so it depends on the crate's manifest, lock and target list and the engine, not on its sources or tests. The package reuses that target directory, runs `cargo build` and `cargo test --no-run` with `--profile release --target x86_64-unknown-linux-gnu`, installs the binaries and exports the test harnesses with their manifest; it runs no tests. `//emulation:fujimod-xm1-tests` executes every exported harness with one test thread; the crate has no doctests, the one kind of test a harness export would miss. Cargo features listed in `features` (default none) apply to both derivations. The repository `lab_fujimod_xm1` builds it with the crate files listed in `repositories.bzl` and exports the binary and its run document to `//emulation:fujimod-flash-boot-check`, and `fujimod-xm1-native-case` as `//emulation:native-runner`. FujiMod repositories build only when a target needs them, through the ordinary unprivileged Nix daemon route with one Nix job and two cores per invocation (`--max-jobs 1 --cores 2`); Cargo's job count is the Nix build's core count. Direct package builds use the same concurrency flags, for example `nix-build build-support/fujimod.nix --max-jobs 1 --cores 2`. Builds do not use `sudo`, `ROOTLOCAL`, a local store, cgroup containment or emulator slots. Emulator runtime protections above are separate and unchanged. The other Nix packages keep `--max-jobs 2 --cores 2`. Devenv does not build FujiMod.

The SDK's `out` output contains runtime executables and `share/fujimod-xm1/`; its `tests` output contains `libexec/fujimod-xm1-tests/` and the harness manifest. `lab_fujimod_xm1` selects `out`, while `lab_fujimod_xm1_tests` selects `tests` from the same derivation. Runtime evidence roots should retain `out`; retain `tests` when citing test executables. The runtime closure excludes the test output. Existing rooted monolithic SDKs remain unchanged, so the split reduces future retention rather than reclaiming historical storage. The checkpoint model identity includes `fujimod-xm1.nix`; packaging edits invalidate incompatible checkpoints through the existing restore check.

Packaging and compiled-code edit measurements are recorded in `E-FUJIMOD-SDK-OUTPUTS-150`. The split changes retention rather than compilation scope; the default SDK still builds every binary and exported harness.

Routine native qualification uses `fujimod-xm1.nix` with `nativeOnly = true`, exposed by `lab_fujimod_native` and `lab_fujimod_native_tests`. It builds `fujimod-xm1-native-case` and the `native_case` integration harness from a generated manifest that preserves the original dependencies and features but declares only that binary. [Cargo otherwise builds binary targets when an integration test is selected](https://doc.rust-lang.org/cargo/commands/cargo-test.html#target-selection). The variant reuses the full SDK's Crane dependency archive. `//emulation:native-sdk-tests` executes its complete harness manifest; `//emulation:native-runner-tests` exercises the caller-facing native contract. The full integration boundary remains `//emulation:fujimod-xm1-tests`, which executes every full-SDK harness.

`FujiModNativePaths` binds native-only Haskell consumers to this variant. `FujiModPaths` continues to bind full-system drivers and bridges to the full SDK. Native qualification does not require the full SDK through the generated path module.

`E-FUJIMOD-NATIVE-TARGETS-150` records one matched compiled-code edit and the same 74 native Rust cases plus the same native-runner suite. End-to-end time includes shell activation, admission, dependency realization, compilation and tests. Both variants reuse existing dependency artifacts; the targeted sample also realizes its new manifest generator input.

| Seconds | Full SDK | Native targets |
| --- | ---: | ---: |
| End-to-end | 466.9 | 85.8 |
| Admitted build and tests | 228.0 | 75.4 |
| Host-build lock wait | 234.3 | 6.0 |

The admitted saving is 152.6 seconds, about 67%, exceeding the experiment's 30% and 60-second adoption threshold independently of the different queue waits. This is one pair on a contended host, not a statistical speed estimate. The temporary Rust probe is removed; full integration coverage and test deadlines are unchanged.

The variants share dependency artifacts, not compiled SDK source artifacts. Full integration compiles the SDK source crate again from the shared archive. This improves routine qualification latency, not total compilation work for a single edit followed immediately by full integration.

`fujimod.nix`'s Cargo check hook derives `RUST_TEST_THREADS` from `NIX_BUILD_CORES`; the package sets `dontUseCargoParallelTests`, which makes that hook use one test thread.

### Prebuilt FujiMod repository overrides

Bazel 7 bzlmod requires canonical repository names for these `--override_repository` flags: `_main~lab_dependencies~lab_fujimod` and `_main~lab_dependencies~lab_fujimod_xm1`. The apparent names `lab_fujimod` and `lab_fujimod_xm1` leave the generated Nix repositories active and can trigger an unintended SDK build. Each override directory must expose the corresponding Bazel repository, not only an SDK store output.

An override for `//emulation:fujimod-xm1-tests` also needs `_main~lab_dependencies~lab_fujimod_xm1_tests`, exposing the separate test output's manifest and harness filegroups.

```sh
devenv shell -- bazel --batch --output_base="$HOME/.cache/bazel/latent-image-$AGENT" \
  build --jobs=2 \
  --override_repository=_main~lab_dependencies~lab_fujimod="$MODEL_REPOSITORY" \
  --override_repository=_main~lab_dependencies~lab_fujimod_xm1="$SDK_REPOSITORY" \
  //emulation:first-stage-witness //emulation:fujimod-flash-boot-check
```

Before executing either launcher, check that generated `bazel-bin/emulation/FujiModPaths.hs` names the intended immutable SDK for its driver, bridges and run document. Bind the launcher, SDK binaries, run document and firmware inputs to the retained run provenance. The [startup replay commands](../emulation/README.md#owned-first-stage-witness) name the reviewed public repository adapters. A compiled launcher binding does not qualify its runtime scenarios.


## macOS host

macOS on Apple silicon builds the same graph from the same pinned inputs and runs the emulators. What differs:

- `//build-support:host` takes its OS and CPU from Bazel's host platform and adds Nix support, so each host selects its own Nix toolchains.
- `.bazelrc`'s `macos` config, read through `--enable_platform_specific_config`, passes devenv's `SDKROOT` and `MACOSX_DEPLOYMENT_TARGET` to actions and sets `--macos_minimum_os=14.0`, the pinned nixpkgs darwin libraries' minimum. Bazel's own default targets macOS 10.11, where `clock_gettime` is unavailable.
- Unicorn is `lib/libunicorn.2.dylib`: `unicorn-x70.nix` exposes the versioned library as `library`, and `lab_unicorn` selects it by OS. The viewer's extension is installed from `lib_native.dylib`.
- FujiMod's macOS-only `apple-cf` dependency builds a Swift bridge, so `fujimod.nix` and `fujimod-xm1.nix` add nixpkgs Swift; `fujimod-xm1.nix` links the SDK's Swift overlays and `-lobjc`. FujiMod defaults its H.264 encoder to VideoToolbox on macOS; the X-M1 run document selects `software`.
- `exr2-gcc.nix` applies x70view's macOS host patches and clang's GNU89 warning relaxations.
- APFS is case-insensitive, so GHC's default `.` search path resolves module `Emulation.X` to `emulation/X.hs`. A `Main` beside an `Emulation/` module of the same name builds with `-i` (`_NO_DOT_SEARCH` in `emulation/BUILD.bazel`).
- `host-build` and emulator slots find no systemd user session and run without their memory caps. Without `/proc/self/exe`, a slot opens its executable path before the slot wait and pins its copy from that handle.
- Targets that need systemd, `/proc` or glibc declare `target_compatible_with = ["@platforms//os:linux"]`, and `bazel build //...` and `bazel test //...` skip them: `//build-support:storage-maintenance` and its tests, `//reports/review:f03-critical`.
- Darwin refuses a 256 MiB `RLIMIT_AS`, so `lz/fflzd.c` and the framing probe keep their CPU, file-size and wall-clock limits there without the address-space limit.
- Transport tests stage journaled sessions on `/dev/shm` where it exists, else in the test's temporary directory.
- The RAM-push review records pin the relink toolchain's store paths and the `//replacement/bank:bank` archive bytes, and both differ on macOS: the archive's symbol names carry host-dependent crate hashes. The camera's RAM-push pins refuse macOS relinks; build camera payloads on Linux. The linked images do not carry those hashes: the bank link takes only the archive's `bank` member, and the records' [linked-image digests](../transport/README.md#linked-images) are checked on both hosts.
- Unicorn on Apple silicon reports a sub-word store's whole source register to memory hooks; the native-case runner records only the stored bytes.

The RAM-push review gates are tagged `manual` on every host and run in the [pre-go gate](../transport/README.md#pre-go-gate).

## Extending the graph

Add dependencies through pinned module/Nix inputs and explicit target declarations. Update `.bazelversion` and the devenv Bazel package together; regenerate the module lock, format with buildifier, and validate all targets. Record both lockfile hashes and effective build flags with experiment artifacts. Host checks do not verify firmware architecture, target ABI, or camera behavior.

Nix-backed actions rely on the Nix store and current host platform. Remote workers need equivalent declared toolchain support before remote execution is enabled. Private camera data and workspace tool metadata are excluded from wildcard package discovery by `.bazelignore`; source and redistributable fixtures remain visible. Keep private artifacts out of shared caches unless an explicitly private cache scope is established.
