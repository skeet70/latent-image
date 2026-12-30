"""K9's variants: (suffix, domain, features), the build, the two body-run controls and two native mutants."""

K9_BUILDS = [
    ("", "a", []),
    ("-lost-insert-control", "a", ["lost-insert-control"]),
    ("-wrong-priority-control", "a", ["wrong-priority-control"]),
    ("-mutant-insert-no-select", "a", ["mutant-insert-no-select"]),
    ("-mutant-remove-keep-bit", "a", ["mutant-remove-keep-bit"]),
    ("", "b", []),
    ("-mutant-insert-no-select", "b", ["mutant-insert-no-select"]),
    ("-mutant-remove-keep-bit", "b", ["mutant-remove-keep-bit"]),
]
