ENTRY(xm1_rtos_timer_insert)

/* The stock timer extent [0xd4a10,0xd4eec), split at the four stock entries. */
MEMORY {
  from_initialize (rx) : ORIGIN = 0xd4a10, LENGTH = 0x210
  timer_insert (rx) : ORIGIN = 0xd4c20, LENGTH = 4
  after_insert (rx) : ORIGIN = 0xd4c24, LENGTH = 0x44
  from_remove (rx) : ORIGIN = 0xd4c68, LENGTH = 0xe4
  from_tick (rx) : ORIGIN = 0xd4d4c, LENGTH = 0x1a0
}

INCLUDE timer-k1-sections.ld

ASSERT(xm1_rtos_timer_initialize == 0xd4a10, "initializer entry moved")
ASSERT(xm1_rtos_timer_insert == 0xd4c20, "insert entry moved")
ASSERT(xm1_rtos_timer_remove == 0xd4c68, "remove entry moved")
ASSERT(xm1_rtos_timer_tick == 0xd4d4c, "tick entry moved")
ASSERT(__timer_module_end == 0xd4eec, "timer module end moved")
