.syntax unified
.arm

@ driver_write_output_word_1c's FIFO-control mask (E-XM1-SPI0-FIFO-CONTROL-UNINITIALISED-150). The stager publishes
@ `b xm1_saclac_fifo_control_mask` over `orr r3, r3, r1` at 0x64c5e0 (Replacement.Saclac.SiteGuard siteGuards):
@ r1 is the function's never-initialised local, r3 FIFO_CONTROL's upper half. A local whose upper half is zero is
@ ORed in as stock does; one with residue there is replaced by 0x3311, the six bits the function sets. Either way
@ the store `str r3, [r2]` at 0x64c5e4 follows. Only r12 and the flags change, both dead at the site; no memory,
@ no stack. XM1_SACLAC_FIFO_FORCED (bank variant -fifo-forced, never ships) sets the local's bit 16 in the test so
@ every call takes the masked path.
@ C1's hook: C1's count and record of a masked store (guard row 19, site 0x0397) become an option under C1's define,
@ a `blne` to its recorder between the second `orrne` and the return branch; the recorder takes r1 and the
@ masked r3, keeps r0-r3 and runs on its guard stack. The mask itself is the same in every build.
.section .text.xm1_saclac_fifo_control_mask,"ax",%progbits
.balign 4
.global xm1_saclac_fifo_control_mask
.type xm1_saclac_fifo_control_mask,%function
xm1_saclac_fifo_control_mask:
#ifdef XM1_SACLAC_FIFO_FORCED
    orrs    r12, r1, #0x10000
#else
    lsrs    r12, r1, #16
#endif
    orreq   r3, r3, r1
    orrne   r3, r3, #0x3300
    orrne   r3, r3, #0x11
    b       xm1_stock_64c5e4
.size xm1_saclac_fifo_control_mask, .-xm1_saclac_fifo_control_mask
