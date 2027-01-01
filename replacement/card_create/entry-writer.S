.syntax unified
.arm

.macro enter address, target
.section .entry.\address,"ax",%progbits
    b \target
.endm
    enter 701634, xm1_picture_open
    enter 6ff000, xm1_picture_write
    enter 6ff138, xm1_picture_seek
    enter 6ffb10, xm1_picture_close_entry
    enter 6ffdcc, xm1_picture_close_named
    enter 6ffff4, xm1_picture_close
    enter 703f94, xm1_picture_release
    enter 701e18, xm1_picture_folder
    enter 6ff2b4, picture_erase_folder
    enter 6ff5ec, picture_erase_next
    enter 70e1c4, picture_format
    enter 70e328, picture_format_guarded
    enter 702e30, picture_make_folder
    enter 6faa38, picture_card_starts

.section .text.create_search_calls,"ax",%progbits
    bl xm1_create_search_fat

.section .text.create_search_calls_exfat,"ax",%progbits
    bl xm1_create_search_exfat

@ The instruction each branch replaces, then stock's function. The assembler takes a bare number after b as an offset, so the targets are the linker's symbols.
.macro stock name, rest, first:vararg
.section .text.\name,"ax",%progbits
.global \name
.type \name,%function
\name:
    \first
    b \rest
.size \name, .-\name
.endm
    stock create_stock_open, create_stock_open_rest, push {r4, r5, r6, r7, r8, r9, r10, r11, lr}
    stock picture_stock_write, picture_stock_write_rest, push {r4, r5, r6, r7, r11, lr}
    stock picture_stock_seek, picture_stock_seek_rest, push {r4, r5, r6, r7, r11, lr}
    stock picture_stock_close_entry, picture_stock_close_entry_rest, push {r4, r5, r6, r7, r8, r11, lr}
    stock picture_stock_close_named, picture_stock_close_named_rest, push {r4, r5, r6, r7, r8, r11, lr}
    stock picture_stock_close, picture_stock_close_rest, push {r4, r5, r6, r11, lr}
    stock picture_stock_folder, picture_stock_folder_rest, push {r4, r5, r6, r7, r8, r10, r11, lr}
    stock picture_stock_release, picture_stock_release_rest, str r11, [sp, #-4]!

.section .text.picture_card_starts,"ax",%progbits
.type picture_card_starts,%function
picture_card_starts:
    push {r0, r1, r2, r3, r4, lr}
    bl xm1_picture_card_starts
    pop {r0, r1, r2, r3, r4, lr}
    push {r4, r5, r6, r7, r11, lr}
    b picture_card_start_rest
.size picture_card_starts, .-picture_card_starts

@ Stock's erase and format do not look at open files.
.macro held name, first:vararg
.section .text.\name,"ax",%progbits
.global \name
.type \name,%function
\name:
    push {r0, r1, r2, r3, r4, lr}
    bl xm1_picture_write_gate
    cmp r0, #0
    mov r12, r0
    pop {r0, r1, r2, r3, r4, lr}
    movne r0, r12
    bxne lr
    \first
    b \name\()_rest
.size \name, .-\name
.endm
    held picture_erase_folder, push {r4, r5, r6, r7, r11, lr}
    held picture_erase_next, push {r4, r5, r6, r7, r8, r9, r10, r11, lr}
    held picture_erase_file, push {r4, r5, r6, r7, r8, r9, r10, r11, lr}
    held picture_format, push {r4, r5, r11, lr}
    held picture_format_guarded, push {r4, r5, r11, lr}

@ Any result but 0, 0x106 and 0x109 becomes 5 in the caller.
.section .text.picture_make_folder,"ax",%progbits
.type picture_make_folder,%function
picture_make_folder:
    movw r12, #:lower16:picture_folder_held
    movt r12, #:upper16:picture_folder_held
    ldr r12, [r12]
    cmp r12, #0
    movne r0, #0x100
    bxne lr
    movw r12, #:lower16:picture_card_stop
    movt r12, #:upper16:picture_card_stop
    ldr r12, [r12]
    cmp r12, #0
    movne r0, #0x100
    bxne lr
    push {r4, r5, r6, r7, r8, r9, r10, r11, lr}
    b picture_make_folder_rest
.size picture_make_folder, .-picture_make_folder
