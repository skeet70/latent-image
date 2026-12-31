/* Loader B stock bodies the K3 semaphore entries call: S1 locks and notify, S2 dispatch, the CPU mask pairs and
   the wait helpers. */
xm1_semaphore_stock_acquire = 0xd398c;
xm1_semaphore_stock_release = 0xd39c8;
xm1_semaphore_stock_notify = 0xd3fd4;
xm1_semaphore_stock_dispatch = 0xd3640;
xm1_semaphore_stock_mask = 0xd2560;
xm1_semaphore_stock_restore = 0xd2568;
xm1_semaphore_stock_mask_i = 0xd2574;
xm1_semaphore_stock_restore_i = 0xd257c;
xm1_semaphore_stock_wait_release = 0xd4528;
xm1_semaphore_stock_wait_cancel = 0xd4704;
xm1_semaphore_stock_wait_enqueue = 0xd47c0;
xm1_semaphore_stock_wait_enqueue_timed = 0xd48a4;
