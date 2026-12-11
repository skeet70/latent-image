# The `-c1-stubs` linker script: saclac.ld with each wrapped stock symbol (`names`, space
# separated) bound to its counting stub `__wrap_<name>` and its stock address moved to
# `__c1_stock_<name>`, which the stub branches to. lld's --wrap cannot do this: it does not
# redirect symbols a linker script assigns.
BEGIN {
    n = split(names, list, " ")
    for (i = 1; i <= n; i++) wrapped[list[i]] = 1
}
{
    if (match($0, /[A-Za-z_][A-Za-z0-9_]* = 0x[0-9a-f]+/)) {
        name = substr($0, RSTART, index(substr($0, RSTART), " = ") - 1)
        if (name in wrapped) {
            stock = $0
            sub(name " = ", "__c1_stock_" name " = ", stock)
            print stock
            sub(/ = 0x[0-9a-f]+/, " = __wrap_" name)
            seen[name] = 1
        }
    }
    print
}
END {
    for (name in wrapped) if (!(name in seen)) { print "no stock assignment for " name > "/dev/stderr"; exit 1 }
}
