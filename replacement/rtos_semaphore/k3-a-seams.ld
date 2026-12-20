/* Loader A stock bodies the K3 semaphore entries call: S1 locks and notify, S2 dispatch, the CPU mask pairs and
   the wait helpers. */
xm1_semaphore_stock_acquire = 0x439d8;
xm1_semaphore_stock_release = 0x43a14;
xm1_semaphore_stock_notify = 0x44018;
xm1_semaphore_stock_dispatch = 0x43640;
xm1_semaphore_stock_mask = 0x42560;
xm1_semaphore_stock_restore = 0x42568;
xm1_semaphore_stock_mask_i = 0x42574;
xm1_semaphore_stock_restore_i = 0x4257c;
xm1_semaphore_stock_wait_release = 0x44568;
xm1_semaphore_stock_wait_cancel = 0x44744;
xm1_semaphore_stock_wait_enqueue = 0x44800;
xm1_semaphore_stock_wait_enqueue_timed = 0x448e4;
