"""K7b's variants: (suffix, domain, features), the build, the body-run controls and two native mutants."""

K7B_BUILDS = [
    ("", "a", []),
    ("-lost-boost-control", "a", ["lost-boost-control"]),
    ("-fifo-only-control", "a", ["fifo-only-control"]),
    ("-mutant-skip-requeue", "a", ["mutant-skip-requeue"]),
    ("-mutant-timeout-zero", "a", ["mutant-timeout-zero"]),
    # Domain B, over stock loader B, for the native oracles: the build, and mutants they must refuse.
    ("", "b", []),
    ("-mutant-skip-requeue", "b", ["mutant-skip-requeue"]),
    ("-mutant-timeout-zero", "b", ["mutant-timeout-zero"]),
]
