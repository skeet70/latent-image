"""K9's variants: (suffix, features), the build, the two body-run controls and two native mutants."""

K9_BUILDS = [
    ("", []),
    ("-lost-insert-control", ["lost-insert-control"]),
    ("-wrong-priority-control", ["wrong-priority-control"]),
    ("-mutant-insert-no-select", ["mutant-insert-no-select"]),
    ("-mutant-remove-keep-bit", ["mutant-remove-keep-bit"]),
]
