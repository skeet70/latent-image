/* Loader B stock bodies the K2 bodies call: scheduler S1/S2, the owned K1 timer entries, wait helpers,
   CPU masks and the divider. */
xm1_rtos_scheduler_acquire = 0xd398c;
xm1_rtos_scheduler_release = 0xd39c8;
xm1_rtos_scheduler_insert = 0xd3c60;
xm1_rtos_scheduler_remove = 0xd3cdc;
xm1_rtos_scheduler_reset = 0xd3d8c;
xm1_rtos_scheduler_prepare = 0xd3f2c;
xm1_rtos_scheduler_notify = 0xd3fd4;
xm1_rtos_scheduler_save = 0xd3640;
xm1_rtos_data_queue_stock_insert_timer = 0xd4c20;
xm1_rtos_data_queue_stock_remove_timer = 0xd4c68;
xm1_fixed_pool_stock_acquire = 0xd398c;
xm1_fixed_pool_stock_release = 0xd39c8;
xm1_fixed_pool_stock_notify = 0xd3fd4;
xm1_fixed_pool_stock_dispatch = 0xd3640;
xm1_fixed_pool_stock_mask = 0xd2560;
xm1_fixed_pool_stock_restore = 0xd2568;
xm1_fixed_pool_stock_save_irq = 0xd2574;
xm1_fixed_pool_stock_restore_irq = 0xd257c;
xm1_fixed_pool_stock_wait_release = 0xd4528;
xm1_fixed_pool_stock_wait_cancel = 0xd4704;
xm1_fixed_pool_stock_wait_enqueue = 0xd47c0;
xm1_fixed_pool_stock_wait_enqueue_timed = 0xd48a4;
xm1_fixed_pool_stock_uidivmod = 0xdda30;
__aeabi_uidivmod = 0xdda30;
__aeabi_uidiv = 0xdda30;
