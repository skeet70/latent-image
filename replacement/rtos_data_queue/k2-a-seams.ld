/* Loader A stock bodies the K2 bodies call: scheduler S1/S2, the owned K1 timer entries, wait helpers,
   CPU masks and the divider. */
xm1_rtos_scheduler_acquire = 0x439d8;
xm1_rtos_scheduler_release = 0x43a14;
xm1_rtos_scheduler_insert = 0x43ca4;
xm1_rtos_scheduler_remove = 0x43d20;
xm1_rtos_scheduler_reset = 0x43dd0;
xm1_rtos_scheduler_prepare = 0x43f70;
xm1_rtos_scheduler_notify = 0x44018;
xm1_rtos_scheduler_save = 0x43640;
xm1_rtos_data_queue_stock_insert_timer = 0x44c60;
xm1_rtos_data_queue_stock_remove_timer = 0x44ca8;
xm1_fixed_pool_stock_acquire = 0x439d8;
xm1_fixed_pool_stock_release = 0x43a14;
xm1_fixed_pool_stock_notify = 0x44018;
xm1_fixed_pool_stock_dispatch = 0x43640;
xm1_fixed_pool_stock_mask = 0x42560;
xm1_fixed_pool_stock_restore = 0x42568;
xm1_fixed_pool_stock_save_irq = 0x42574;
xm1_fixed_pool_stock_restore_irq = 0x4257c;
xm1_fixed_pool_stock_wait_release = 0x44568;
xm1_fixed_pool_stock_wait_cancel = 0x44744;
xm1_fixed_pool_stock_wait_enqueue = 0x44800;
xm1_fixed_pool_stock_wait_enqueue_timed = 0x448e4;
xm1_fixed_pool_stock_uidivmod = 0x4da6c;
__aeabi_uidivmod = 0x4da6c;
__aeabi_uidiv = 0x4da6c;
