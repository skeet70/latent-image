"""K7b's variants: (suffix, features), the build, the body-run controls and two native mutants."""

K7B_BUILDS = [
    ("", []),
    ("-lost-boost-control", ["lost-boost-control"]),
    ("-fifo-only-control", ["fifo-only-control"]),
    ("-mutant-skip-requeue", ["mutant-skip-requeue"]),
    ("-mutant-timeout-zero", ["mutant-timeout-zero"]),
]
