/* Loader A stock bodies the K4 flag entries call: S1 locks, reset, prepare, insert and notify, S2 dispatch, the I+F
   mask pair, K1's timer remove and the wait helpers. */
xm1_flag_stock_acquire = 0x439d8;
xm1_flag_stock_release = 0x43a14;
xm1_flag_stock_insert = 0x43ca4;
xm1_flag_stock_reset = 0x43dd0;
xm1_flag_stock_prepare = 0x43f70;
xm1_flag_stock_notify = 0x44018;
xm1_flag_stock_dispatch = 0x43640;
xm1_flag_stock_mask = 0x42560;
xm1_flag_stock_restore = 0x42568;
xm1_flag_stock_remove_timer = 0x44ca8;
xm1_flag_stock_wait_release = 0x44568;
xm1_flag_stock_wait_enqueue = 0x44800;
xm1_flag_stock_wait_enqueue_timed = 0x448e4;
