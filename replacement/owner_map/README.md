# Owner map

`owner-map.sh INPUTS OUT` gives every stock function one state: owned, retired, planned, source without an image plan, or no plan. Run it again after each frozen image. The current totals are in the [replacement inventory](../../reports/replacement-inventory-baseline.md#owner-map).

```sh
devenv shell -- run-output exec --label owner-map -- bash -c 'bash replacement/owner_map/owner-map.sh INPUTS "$XM1_RUN_RESULT"'
```

`OWNER_MAP_SOURCE` names another `replacement` directory to look for source in, for work that is not merged yet.

It reads the decoded firmware under `private-data/analysis/x-m1-1.50`, the x70view checkout beside the main checkout (`XM1_DECOMP_REPO`) and an index built by `build-support/xm1-decomp.sh`. `OUT` gets `owner-map.tsv`, `tables.md` and `profiles.tsv`. The table names stock functions and stays outside the repository.

## Inputs

Paths are relative to the main checkout. Fields are separated by tabs.

| File in `INPUTS` | Fields |
| --- | --- |
| `images.tsv` | label, title, state, FFBOOT path, `root` or `-`. In build order. |
| `links.txt` | directories with the linked ELF files of those images |
| `profiles.tsv` | title, `census`, address-count JSON; or title, `windows`, observer output directory, first and last checkpoint, the sampled tick windows. May be empty. |

An image's state is `frozen`, `trunk` (staged, on top of the frozen ones), `trial` (staged beside them) or `linked` (never staged as a parent). The last `frozen` or `trunk` image is the one described. `root` marks an image that links the owned Task 43.

## Plans

- `kernel-plan.tsv`: both loaders, function by function.
- `file-plan.tsv`: the card and filesystem.
- `root-callbacks.txt`: stock entries that Task 43 calls through a computed address. The reference scan cannot see them.
- `records.awk`: the boot records.

Update these files when a plan changes. Everything called "owned" comes from the image's bytes and the linked files, never from the plans.

## Limits

- A stock function counts as retired when no live code or table names it. Calls through computed addresses are missed, so check a new image against an execution profile: the script prints how many executed functions it found unreachable.
- Use one window over a whole phase. Windows at a fixed step fall in step with the firmware's own timers and give wrong shares.
- "Source: by file" means only that a package names the function's x70view file.
- Rebuilding the linked files of an old image can change its matches. Keep the files with the frozen image.
