.syntax unified
.arm

#ifdef FP_K2
/* Each entry passes its Service discriminant in r3 to xm1_rtos_fixed_pool_service. */
.macro fp_entry sec, name, code
    .section \sec,"ax",%progbits
    .global \name
    .type \name,%function
\name:
    mov r3, #\code
    b xm1_rtos_fixed_pool_service
    .size \name, .-\name
.endm
#else
.macro fp_entry sec, name, code
    .section \sec,"ax",%progbits
    .global \name
    .type \name,%function
\name:
    b \name\()_body
    .size \name, .-\name
.endm
#endif

fp_entry .text.fp_entry_create, xm1_rtos_fixed_pool_create, 0
#ifndef FP_NO_DELETE
fp_entry .text.fp_entry_delete, xm1_rtos_fixed_pool_delete, 1
#endif
fp_entry .text.fp_entry_get, xm1_rtos_fixed_pool_get, 2
fp_entry .text.fp_entry_poll, xm1_rtos_fixed_pool_poll, 3
fp_entry .text.fp_entry_timed, xm1_rtos_fixed_pool_timed_get, 4
fp_entry .text.fp_entry_release, xm1_rtos_fixed_pool_release, 5
fp_entry .text.fp_entry_unchecked, xm1_rtos_fixed_pool_poll_unchecked, 6
