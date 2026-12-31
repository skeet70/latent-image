.syntax unified
.arm
.section .text.card_survey_scan_branch,"ax",%progbits
    b xm1_card_survey_scan

@ The instruction the branch at 0x719de0 replaces, then stock's scan.
.section .text.card_survey_stock_scan,"ax",%progbits
.global card_survey_stock_scan
.type card_survey_stock_scan,%function
card_survey_stock_scan:
    push {r4, r5, r6, r7, r8, r9, r10, r11, lr}
    b card_survey_stock_scan_rest
.size card_survey_stock_scan, .-card_survey_stock_scan
