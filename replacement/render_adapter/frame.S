.syntax unified
.arm

@ Published at 0x006d7920. Builds the stock frame (I4:6d7920-6d7928), takes the lock 0x6d9478 (I4:6d792c) and zeroes
@ the wait's output word at r11-0x20 (I4:6d7930-6d7934). rb_render_frame_commit runs the step up to the wait; a nonzero
@ result unlocks and is the step's return, as at I4:6d7ddc-6d7dfc, otherwise it waits like I4:6d7d94-6d7da0 and returns 0
@ like I4:6d7df4-6d7dfc. The FujiMod presented-frame tracker observes rb_render_frame_after_wait (r0 = wait result) and
@ rb_render_frame_finish (r4 = result) with r11 as the frame identity, as at the stock 0x6d7da4 and 0x6d7df4; it
@ checks both instruction words.
.section .text.rb_render_frame_entry,"ax",%progbits
.balign 4
.global rb_render_frame_entry
.type rb_render_frame_entry,%function
rb_render_frame_entry:
    push {r4, r5, r6, r7, r8, r11, lr}
    add r11, sp, #24
    sub sp, sp, #20
    bl rb_render_call_6d9478
    mov r0, #0
    str r0, [r11, #-0x20]
    bl rb_render_frame_commit
    movs r4, r0
    beq 2f
    bl rb_render_call_6d9494
    b rb_render_frame_finish
2:
    movw r0, #0xfefe
    sub r1, r11, #32
    mov r2, #100
    bl rb_render_call_7243a8
.global rb_render_frame_after_wait
rb_render_frame_after_wait:
    mov r4, r0
    bl rb_render_frame_complete
    mov r4, #0
.global rb_render_frame_finish
rb_render_frame_finish:
    mov r0, r4
    sub sp, r11, #24
    pop {r4, r5, r6, r7, r8, r11, pc}
.size rb_render_frame_entry, .-rb_render_frame_entry

@ The hand-off 0x6d76ec. Its return address rb_render_frame_hand_off_return is the owned counterpart of the stock
@ hand-off callers 0x6d7b3c/0x6d7c24/0x6d7d10 for the FujiMod bridge, which checks the word there.
.section .text.rb_render_call_6d76ec,"ax",%progbits
.balign 4
.global rb_render_call_6d76ec
.type rb_render_call_6d76ec,%function
rb_render_call_6d76ec:
    push {r4, lr}
    movw r12, #:lower16:0x6d76ec
    movt r12, #:upper16:0x6d76ec
    blx r12
.global rb_render_frame_hand_off_return
rb_render_frame_hand_off_return:
    pop {r4, pc}
.size rb_render_call_6d76ec, .-rb_render_call_6d76ec

@ The front-byte advance I4:6d7d30-6d7d58; returns the new front byte. rb_render_frame_front_store (r2 = the
@ incremented byte) is the owned counterpart of the store at 0x6d7d44 for the FujiMod bridge, which checks its word.
.section .text.rb_render_frame_advance_front,"ax",%progbits
.balign 4
.global rb_render_frame_advance_front
.type rb_render_frame_advance_front,%function
rb_render_frame_advance_front:
    movw r3, #0x2098
    movt r3, #0x8e
    ldrb r2, [r3, #0x160]
    add r2, r2, #1
    uxtb r2, r2
.global rb_render_frame_front_store
rb_render_frame_front_store:
    strb r2, [r3, #0x160]
    cmp r2, #1
    movhi r2, #0
    strbhi r2, [r3, #0x160]
    mov r0, r2
    bx lr
.size rb_render_frame_advance_front, .-rb_render_frame_advance_front

@ The one-shot the scanout bridge registers in place of 0x6d80f0's {0x6d7f30, 0, 2, 0}. It records the delivery in
@ the latch, releases its frame and branches to 0x6d7f30, which posts 0xfefe at the scheduler's stack depth.
.section .text.rb_render_frame_scanout_delivery,"ax",%progbits
.balign 4
.global rb_render_frame_scanout_delivery
.type rb_render_frame_scanout_delivery,%function
rb_render_frame_scanout_delivery:
    push {r4, lr}
    bl rb_render_frame_scanout_delivered
    pop {r4, lr}
    b rb_render_stock_6d7f30
.size rb_render_frame_scanout_delivery, .-rb_render_frame_scanout_delivery

RB_RENDER_CALL rb_render_call_6d9478, 0x6d9478, 0
RB_RENDER_CALL rb_render_call_6d9494, 0x6d9494, 0
RB_RENDER_CALL rb_render_call_6499d0, 0x6499d0, 0
RB_RENDER_CALL rb_render_call_6cfc68, 0x6cfc68, 0
RB_RENDER_CALL rb_render_call_6d70a8, 0x6d70a8, 0
RB_RENDER_CALL rb_render_call_6d788c, 0x6d788c, 0
RB_RENDER_CALL rb_render_call_6d724c, 0x6d724c, 1
RB_RENDER_CALL rb_render_call_7243a8, 0x7243a8, 0
RB_RENDER_CALL rb_render_call_723ce8, 0x723ce8, 0
RB_RENDER_CALL rb_render_call_6d7324, 0x6d7324, 0
RB_RENDER_CALL rb_render_call_6d909c, 0x6d909c, 0
RB_RENDER_CALL rb_render_call_88bf94, 0x88bf94, 1
RB_RENDER_CALL rb_render_call_88d620, 0x88d620, 0
RB_RENDER_CALL rb_render_call_887280, 0x887280, 0
RB_RENDER_CALL rb_render_call_858e60, 0x858e60, 0
RB_RENDER_CALL rb_render_call_858c04, 0x858c04, 0
RB_RENDER_CALL rb_render_call_858b78, 0x858b78, 0
RB_RENDER_CALL rb_render_call_858c90, 0x858c90, 0
RB_RENDER_CALL rb_render_call_858d24, 0x858d24, 0
RB_RENDER_CALL rb_render_call_85a1b0, 0x85a1b0, 0
RB_RENDER_CALL rb_render_call_858748, 0x858748, 0
RB_RENDER_CALL rb_render_call_8587c4, 0x8587c4, 0
RB_RENDER_CALL rb_render_call_8588cc, 0x8588cc, 0
RB_RENDER_CALL rb_render_call_858950, 0x858950, 0
RB_RENDER_CALL rb_render_call_858af4, 0x858af4, 0
RB_RENDER_CALL rb_render_call_8589dc, 0x8589dc, 0
RB_RENDER_CALL rb_render_call_85afbc, 0x85afbc, 0
RB_RENDER_CALL rb_render_call_85ab88, 0x85ab88, 0
RB_RENDER_CALL rb_render_call_85b930, 0x85b930, 0
RB_RENDER_CALL rb_render_call_8586d8, 0x8586d8, 0
