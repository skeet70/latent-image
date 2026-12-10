## Owned subsystems the image links

| Subsystem | Landed as | Crates (symbols) | Entry points |
|---|---|---|---|
| Bank root: dispatcher, driver, router, task-43 stack, heap break, C1 telemetry configuration | `//replacement/saclac:saclac-image` | `xm1_saclac` (6) | 12: `xm1_c1_panic_record`, `xm1_saclac_check_stack_guard`, `xm1_saclac_create_task`, `xm1_saclac_dispatch`, `xm1_saclac_driver`, `xm1_saclac_heap_extend`, ... |
| Root and its units (saclac root, controllers, calc, config, imaging, focus search, lens drive, peers, profiles, shot sequence, focus measurement) | `//replacement/saclac/root:root` | `xm1_saclac_root` (704), `xm1_saclac_controllers` (158), `xm1_saclac_shared` (63), `xm1_saclac_interface` (108), `xm1_saclac_peers` (4), `xm1_saclac_config` (71), `xm1_saclac_imaging` (51), `xm1_saclac_calc` (311), `xm1_saclac_focus_search` (135), `xm1_saclac_lens_drive` (8), `xm1_saclac_profile_geometry` (220), `xm1_saclac_profile_records` (148), `xm1_saclac_search_bindings` (83), `xm1_focus_measurement_round` (73), `xm1_shot_sequence` (217) | 52: `xm1_saclac_root_adjustment_synchronized`, `xm1_saclac_root_lens_synchronized`, `xm1_saclac_root_subject_selected`, `xm1_saclac_root_lens_status`, `xm1_saclac_root_lens_corrected`, `xm1_saclac_root_exposure_evaluated`, ... |
| Kernel slot table | `//replacement/kernel:arm` | `xm1_kernel` (48) | 2: `xm1_kernel_enter_slot_untraced`, `xm1_kernel_enter_slot` |
| RTOS object family (event flags, mailboxes, waits), domains A and B | `//replacement/rtos_objects:objects-bank-a, objects-bank-b` | `xm1_rtos_objects_bank_a` (40), `xm1_rtos_objects_bank_b` (40) | 38: `xm1_rtos_objects_release_a`, `xm1_rtos_objects_release_b`, `xm1_rtos_objects_check_a`, `xm1_rtos_objects_check_b`, `xm1_rtos_objects_family_flag_clear_a`, `xm1_rtos_objects_family_flag_clear_b`, ... |
| RTOS global lock | `//replacement/rtos_global_lock:global-lock-component` | none (named symbols only) | 6: `helper_observe`, `helper_release`, `helper_try`, `xm1_rtos_global_lock_observe`, `xm1_rtos_global_lock_release`, `xm1_rtos_global_lock_try` |
| RTOS own-first slots | `//replacement/rtos_own_first:own-first-a-component` | none (named symbols only) | 4: `xm1_rtos_own_first_slot_1618`, `xm1_rtos_own_first_slot_1618_body`, `xm1_rtos_own_first_slot_164`, `xm1_rtos_own_first_slot_168` |
| Image 5 decoder | `//replacement/image5_load:decoder-arm` | `xm1_image5_decoder` (8) | 5: `xm1_decoder_progress`, `xm1_decoder_complete`, `xm1_decoder_feed`, `xm1_decoder_finish`, `xm1_decoder_init` |
| Task 60 executable loading | `//replacement/executable_loading:arm-root` | `xm1_executable_loading` (24), `xm1_loading_policy` (1) | 9: `xm1_loading_task`, `xm1_loading_request_sync`, `xm1_loading_cancel`, `xm1_loading_configure`, `xm1_loading_initialize`, `xm1_loading_legacy_cancel`, ... |
| File service | `//replacement/file_service:arm` | `xm1_file_service` (48) | 126: `xm1_file_service_entry_open_worker`, `xm1_file_service_entry_write_worker`, `xm1_file_service_entry_close_worker`, `xm1_file_service_entry_close_entry_worker`, `xm1_file_service_entry_file_delete_worker`, `xm1_file_service_entry_filename_set_worker`, ... |
| Display scanout | `//replacement/display_scanout:fixed-bank-owned` | `xm1_display_scanout` (20), `display_scanout_panel` (9) | 12: `xm1_scanout_blank`, `xm1_scanout_capture`, `xm1_scanout_commit`, `xm1_scanout_commit_one`, `xm1_scanout_commit_zero`, `xm1_scanout_group_options`, ... |
| Menu engine and adapter | `//replacement/menu_engine:arm, adapter-fixed-bank` | `menu_engine` (45), `menu_engine_adapter` (307) | 13: `rb_menu_engine_entry`, `rb_menu_engine_call_availability`, `rb_menu_engine_call_initial_row`, `rb_menu_engine_call_notify`, `rb_unit_halt`, `rb_unit_halt_site`, ... |
| Menu widgets and render | `//replacement/menu_widgets:arm, //replacement/render_adapter:arm-frame-fixed-bank, //replacement/render_commands:runtime-arm` | `menu_widgets` (2), `render_adapter` (49), `render_commands` (10) | 117: `rb_call_preview_clear`, `rb_render_picker_entry`, `rb_render_pane_entry`, `rb_render_call_43550`, `rb_render_call_7221c8`, `rb_render_call_61ce1c`, ... |
| Modal runtime | `//replacement/modal_runtime:arm-modal75-fixed-bank` | `modal_runtime` (6) | 4: `rb_modal_call_prehook`, `rb_modal_call`, `rb_modal_entry`, `rb_modal_dispatch` |
| Property service and settings storage core (menu property writes) | `//replacement/property_service:property-service-fixed-bank, //replacement/settings_storage:property-core` | `xm1_property_service` (19), `xm1_settings_storage_core` (19) | 9: `xm1_storage_store8`, `xm1_storage_store16`, `xm1_storage_diagnostic`, `xm1_storage_write`, `xm1_storage_report`, `xm1_storage_output8`, ... |
| Power lifecycle and power services | `//replacement/power_lifecycle:arm-core, services-arm` | `xm1_power_lifecycle` (60), `xm1_power_services` (35) | 73: `xm1_power_standby_task`, `xm1_power_save_irq`, `xm1_power_restore_irq`, `xm1_power_cache_disable`, `xm1_power_cache_enable`, `xm1_power_dcache_clean_invalidate_all`, ... |
| Calibration core | `//replacement/calibration_core` | `xm1_calibration_core` (16) | none |
| Callback core | `//replacement/callback_core:arm` | `xm1_callback_core` (4) | none |
| Lens transport | `//replacement/lens_transport` | `xm1_lens_transport` (6) | none |
| Vendor protocol (settings core) | `//replacement/vendor_protocol:core-arm, settings-core-arm` | `xm1_vendor_protocol` (1) | none |
| C1 trace (records, counters, dispatch census, CPU exception hook) | `//replacement/trace:arm` | `xm1_trace` (32) | 2: `xm1_trace_exception_hook`, `xm1_trace_exception` |
| C1 persistence lock (device-write guards and refusers) | `//replacement/persistence_guard:arm` | `xm1_persistence_guard` (5) | 21: `xm1_c1_guard_write_physical_blocks`, `xm1_c1_guard_erase_physical_blocks`, `xm1_c1_guard_write_mapped_blocks`, `xm1_c1_guard_erase_mapped_blocks`, `xm1_c1_guard_write_mapped_blocks_default`, `xm1_c1_guard_write_mapped_bytes`, ... |

## Landed owned subsystems with no code or data in the image

| Subsystem | Landed as |
|---|---|
| Owned menu | `//replacement/owned_menu:arm` |
| Time services (tasks 6 and 9) | `//replacement/time_services:image` |
| Record store program/erase and carrier | `//replacement/record_store, //replacement/record_store_carrier` |
| Settings startup resave | `//replacement/settings_storage (native bank)` |
| Custom-settings images | `//replacement/settings_storage (settings_bank_native)` |
| DCF number store | `//replacement/dcf_numbering` |

## Staged variants

| Variant | Change | Expected difference on a session route |
|---|---|---|
| `-c1-control` | C1's telemetry completeness control: Root acquisition's retained-entry hook (site 0x0103, `root/src/stock/acquisition.rs`) removed, every other hook in place. | No records at site 0x0103, where -c1 has an enter and a return record per acquisition entry (v1 idle 8, menu 16); every other site's records equal. |
| `-c1-lens-detect` | Peers' `StockLensDetect` lens source (both S1 lens words) in place of the two-word one. | None while no lens is attached; with a lens, which lens words gate lens-reaching posts (site 0x0201) differs. |
| `-c1-guard-issuers` | The persistence lock's issuer layer alone: the lock-layer guards (device writes, the flash charger at 0x6b5b40) keep their stock words. | Power-off: the settings programs are refused at the NAND command issuers; no records at the lock-layer guard sites (the flash charger's 0x0396 included). |
| `-c1-wrong-driver-store` | Base's `saclac_wrong_driver_store` defect on -c1: the driver sets a command's flag before copying its parameters, not after. The Root judge's control; never ships. | The Root interface compare against stock finds the store order defect, as it does for base's `-wrong-driver-store`; every symbol and trace site as in -c1. |
| `-c1-fifo-forced` | C1Writers' FIFO-control guard control: every FIFO-control store at 0x64c5e0 takes the masked path. Never ships. | The guard stores 0x3311 where stock stores 0x7731 (SPI0 store log), counter 435 counts every call and site 0x0397's records carry the local; -c1 writes stock's values call by call. |
| `-c1-panic-task` | Terminal-event control, never ships: Root's task (43) panics on its first cyclic wake at or after the kernel tick `c1::TERMINAL_EVENT_TICK`. | From that tick: core 0's panic record (`XMPN`, Root's task context) and the bank panic handler's spin in task 43; every earlier record as in -c1. |
| `-c1-panic-handler` | Terminal-event control, never ships: the scanout commit (`xm1_scanout_commit`, interrupt context) panics at its first commit at or after `c1::TERMINAL_EVENT_TICK`. | From that tick: core 0's panic record in interrupt context and the bank panic handler's spin in the scanout interrupt; every earlier record as in -c1. |
| `-c1-panic-core1-task` | Terminal-event control, never ships: the first task-context `Kernel::context` on core 1 at or after `c1::TERMINAL_EVENT_TICK` panics (every C1 twin built with the flavour, as all depend on the kernel). | From that tick: core 1's panic record (task context) and the bank panic handler's spin in that core-1 task; every earlier record as in -c1. |
| `-c1-fault` | Terminal-event control, never ships: Root's task enters a prefetch abort (IFSR 2) into image 4's handler on its first cyclic wake at or after `c1::TERMINAL_EVENT_TICK`; stock's dispatcher, C1's exception hook and stock's report run with stock's resume gate clear. | From that tick: core 0's exception record (`XMEX`, type 3, IFSR 2) and stock's terminal path (shutdown poll, then spin); every earlier record as in -c1. |

## Defect fixes since the frozen feature set (agent/C1Variant 70910a600)

| Fix | Defect |
|---|---|
| Core 1's handler-stack mark is raised from every 16th task-context current-task query on core 1 (`kernel/src/slot_table.rs` `c1_refresh_marks`), in place of domain B's blocking waits. | Final pass: core 1's mark read 4 B against the emulator's 92 B paint. Its tasks made one domain-B wait per session, so the mark was scanned once, before core 1's handlers ran. |
