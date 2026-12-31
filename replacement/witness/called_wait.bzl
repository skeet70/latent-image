"""KD4c's called waits over the banks they change."""

def with_called_wait(bank, limit, out, runs):
    """The command that copies BANK, of at most LIMIT bytes, to OUT and puts the sections RUNS of `vector-wait.elf` at their offsets."""
    return " && ".join([
        "test $$(stat -L -c %%s $(location %s)) -le %d" % (bank, limit),
        "cp $(location %s) $(location %s)" % (bank, out),
        "chmod u+w $(location %s)" % out,
    ] + [
        "$(location @lab_llvm//:bin/llvm-objcopy) -O binary -j %s $(location :vector-wait.elf) $(@D)/run && dd if=$(@D)/run of=$(location %s) bs=1 seek=%d conv=notrunc status=none" % (section, out, offset)
        for section, offset in runs.items()
    ])
