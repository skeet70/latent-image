# Persistence check

[Replacement index](../README.md). Body-B candidate C1's persistence inventory (#186) as host checks over its images.

`persistence-check` lists every reference an image's code or data makes to a retained device-writer entry and admits one only inside a declared boundary stub that nothing in the image references; `persistence-check-c1` requires the C1 bank to have no other, and `persistence-check-controls` requires every control link but `refused` to fail.

`guard-check FFLZD DAT ELF STOCK_IMAGE4 (lock|issuers) OUT_JSON` checks the persistence lock in a staged C1 DAT (`replacement/saclac/stage-c1.sh` runs it on each C1 image): every guard row of `Replacement.Saclac.Artifact` published over its stock word, and each refuser using no more of its stock caller's stack than the stock function.

## Continuations

A guard returns to its stock caller without re-entering the function it guards. The only exception is a continuation declared in `continuingGuards`, whose trampoline stands in for the displaced stock word in one of two ways:

- replay-exact: it executes that word bit for bit right before the transfer;
- transform-by-design: it replaces the word with a transformation that a named value test holds.

It then continues at the site plus four, and both stock words are pinned. `guard-check` refuses any other transfer from a refuser into stock image 4. The C1 banks' shim rows declare the same continuations as `guard-continuation` code exceptions (`replacement/persistence_guard/shims.json`), and `//replacement/shim_check:c1-catalog-tests` requires the two declarations to agree, with the stock words `replacement/stock-entries.json` pins.
