ENTRY(xm1_rtos_timer_insert)

/* The stock timer extent [0x44a50,0x44f2c), split at the four stock entries. */
MEMORY {
  from_initialize (rx) : ORIGIN = 0x44a50, LENGTH = 0x210
  timer_insert (rx) : ORIGIN = 0x44c60, LENGTH = 4
  after_insert (rx) : ORIGIN = 0x44c64, LENGTH = 0x44
  from_remove (rx) : ORIGIN = 0x44ca8, LENGTH = 0xe4
  from_tick (rx) : ORIGIN = 0x44d8c, LENGTH = 0x1a0
}

INCLUDE timer-k1-sections.ld

ASSERT(xm1_rtos_timer_initialize == 0x44a50, "initializer entry moved")
ASSERT(xm1_rtos_timer_insert == 0x44c60, "insert entry moved")
ASSERT(xm1_rtos_timer_remove == 0x44ca8, "remove entry moved")
ASSERT(xm1_rtos_timer_tick == 0x44d8c, "tick entry moved")
ASSERT(__timer_module_end == 0x44f2c, "timer module end moved")
