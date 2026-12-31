/* Loader B stock bodies the K4 flag entries call: S1 locks, reset, prepare, insert and notify, S2 dispatch, the I+F
   mask pair, K1's timer remove and the wait helpers. */
xm1_flag_stock_acquire = 0xd398c;
xm1_flag_stock_release = 0xd39c8;
xm1_flag_stock_insert = 0xd3c60;
xm1_flag_stock_reset = 0xd3d8c;
xm1_flag_stock_prepare = 0xd3f2c;
xm1_flag_stock_notify = 0xd3fd4;
xm1_flag_stock_dispatch = 0xd3640;
xm1_flag_stock_mask = 0xd2560;
xm1_flag_stock_restore = 0xd2568;
xm1_flag_stock_remove_timer = 0xd4c68;
xm1_flag_stock_wait_release = 0xd4528;
xm1_flag_stock_wait_enqueue = 0xd47c0;
xm1_flag_stock_wait_enqueue_timed = 0xd48a4;
