/* What moves in the lens, over stock's bodies in `[0x769e84, 0x76ceb4)`, each entry the rest of lens control calls at its stock address. */
ENTRY(xm1_lens_focus_by)

xm1_lens_runtime = 0x942ab0;
xm1_lens_answers = 0x95b304;
xm1_lens_movements = 0x9160c8;
xm1_lens_last_drive = 0x955e68;
xm1_lens_aperture_kind = 0x829d10;

xm1_lens_mask = 0x42574;
xm1_lens_unmask = 0x4257c;
xm1_lens_timer_start = 0x69b328;
xm1_lens_timer_cancel = 0x69b7a4;
xm1_lens_setting = 0x69f8fc;
xm1_lens_hold_pin = 0x6b8194;
xm1_lens_wait_for_edge = 0x6b8284;
xm1_lens_phase = 0x6c5b44;
xm1_lens_watch_value = 0x6c5b54;
xm1_lens_forget_value = 0x6c5bd8;
xm1_lens_program_version = 0x6c6744;
xm1_lens_current_task = 0x723cb8;
xm1_lens_wait_events = 0x7243a8;
xm1_lens_notify = 0x724558;
xm1_lens_forget_events = 0x724638;
xm1_lens_send = 0x72503c;
xm1_lens_ask_place = 0x744388;
xm1_lens_ask_aperture = 0x7443e4;
xm1_lens_ask_switches = 0x7448d0;
xm1_lens_iris_ready = 0x744b00;
xm1_lens_watch_zoom = 0x744b20;
xm1_lens_forget_zoom = 0x744b64;
xm1_lens_watch_iris = 0x744b84;
xm1_lens_forget_iris = 0x744bc0;
xm1_lens_iris = 0x744be0;
xm1_lens_ask_zoom = 0x744c48;
xm1_lens_ask_unknown = 0x744c6c;
xm1_lens_ask_iris = 0x744c90;
xm1_lens_wait_at_rest = 0x744cb4;
xm1_lens_zoom_has_parts = 0x746018;
xm1_lens_focus_context = 0x746054;
xm1_lens_stop_group = 0x7467a4;
xm1_lens_stop_index = 0x746804;
xm1_lens_stop_number = 0x746834;
xm1_lens_order_class = 0x748018;
xm1_lens_zoom_known = 0x74a214;
xm1_lens_zoom_table = 0x74a740;
xm1_lens_travel = 0x74b05c;
xm1_lens_keep_zoom = 0x767ac8;
xm1_lens_iris_first = 0x768788;
xm1_lens_iris_next = 0x7687f8;
xm1_lens_zoom_parts = 0x7689c0;
xm1_lens_zoom_index = 0x76d9c8;
xm1_lens_take_request = 0x767ae4;
xm1_lens_forget_wants = 0x768938;
xm1_lens_moves_together = 0x768bbc;
xm1_lens_tell_stage = 0x766804;
xm1_lens_announce = 0x7677c0;
xm1_lens_announce_end = 0x767830;
xm1_lens_watch_values = 0x767eac;
xm1_lens_finish = 0x76d5e0;
xm1_lens_keep_place = 0x768040;
xm1_lens_aim = 0x766fc4;
xm1_lens_same_lens = 0x744ce0;
xm1_lens_jobs = 0x95dc24;
xm1_lens_along = 0x95b39c;
xm1_lens_class_goes_alone = 0x767c10;
xm1_lens_kind_goes_alone = 0x766e20;
xm1_lens_watch_zoom_by = 0x767e84;
xm1_lens_split_zoom = 0x74a2f0;
xm1_lens_note_zoom = 0x767dfc;
xm1_lens_zoom_first = 0x74e5c0;
xm1_lens_zoom_places = 0x747b50;
xm1_lens_with_play = 0x747aac;
xm1_lens_rate_for = 0x74a900;
xm1_lens_aperture_goes_alone = 0x767b7c;
xm1_lens_refuse_left_out = 0x7675e8;
xm1_lens_receive = 0x725318;
xm1_lens_inbox = 0x972e94;
xm1_lens_rooms = 0x95dc24;
xm1_lens_good_places = 0x74bd64;
xm1_lens_way_in_limits = 0x74baf4;
xm1_lens_move_aperture = 0x76d884;
xm1_lens_end_request = 0x76736c;
xm1_lens_forget_wait = 0x767200;
xm1_lens_way = 0x76dad4;
xm1_lens_place_for_scale = 0x74a76c;
xm1_lens_wanted_place = 0x7670c0;
xm1_lens_far_place = 0x748730;
xm1_lens_no_distance = 0x7503ec;
xm1_lens_distance = 0x74f9a4;
xm1_lens_has_distance = 0x74fa2c;
xm1_lens_distance_width = 0x74e648;
xm1_lens_distance_kind = 0x74fc64;
xm1_lens_place_at_zoom = 0x74bdd4;
xm1_lens_range = 0x74b5fc;
xm1_lens_machines = 0x957060;
xm1_lens_slept = 0x91988c;
xm1_lens_kept_lens = 0x942bd0;

MEMORY
{
  MACHINES (rx) : ORIGIN = 0x75e71c, LENGTH = 0x75e838 - 0x75e71c
  WHOLE (rx) : ORIGIN = 0x75e838, LENGTH = 0x75f078 - 0x75e838
  BY_DISTANCE (rx) : ORIGIN = 0x75f078, LENGTH = 0x75f1e4 - 0x75f078
  INTO_LIMITS (rx) : ORIGIN = 0x75f1e4, LENGTH = 0x75f300 - 0x75f1e4
  TO_SECOND (rx) : ORIGIN = 0x75f300, LENGTH = 0x75f3f4 - 0x75f300
  TO_THIRD (rx) : ORIGIN = 0x75f3f4, LENGTH = 0x75f4ec - 0x75f3f4
  AT_RATE (rx) : ORIGIN = 0x75f4ec, LENGTH = 0x75f680 - 0x75f4ec
  TO_FIRST (rx) : ORIGIN = 0x75f7a8, LENGTH = 0x75f954 - 0x75f7a8
  COMBINED_WAYS (rx) : ORIGIN = 0x75f954, LENGTH = 0x75fad4 - 0x75f954
  COMBINED (rx) : ORIGIN = 0x75fad4, LENGTH = 0x75fc50 - 0x75fad4
  SPAN (rx) : ORIGIN = 0x75fc50, LENGTH = 0x75fcd0 - 0x75fc50
  TO_SCALE (rx) : ORIGIN = 0x75fcd0, LENGTH = 0x75fe54 - 0x75fcd0
  TASK (rx) : ORIGIN = 0x75fe54, LENGTH = 0x760064 - 0x75fe54
  FOCUS_REQUESTS (rx) : ORIGIN = 0x760064, LENGTH = 0x764720 - 0x760064
  FIRST_ACTIONS (rx) : ORIGIN = 0x764a3c, LENGTH = 0x765bbc - 0x764a3c
  SCALE_ACTIONS (rx) : ORIGIN = 0x765bbc, LENGTH = 0x76610c - 0x765bbc
  ALONG_EVENT (rx) : ORIGIN = 0x766228, LENGTH = 0x76631c - 0x766228
  FORGET_ALONG (rx) : ORIGIN = 0x76631c, LENGTH = 0x766340 - 0x76631c
  ALONG (rx) : ORIGIN = 0x766340, LENGTH = 0x766494 - 0x766340
  START_NEW (rx) : ORIGIN = 0x75f680, LENGTH = 0x75f728 - 0x75f680
  START_AGAIN (rx) : ORIGIN = 0x75f728, LENGTH = 0x75f7a8 - 0x75f728
  START (rx) : ORIGIN = 0x764720, LENGTH = 0x764a24 - 0x764720
  RANGE (rx) : ORIGIN = 0x7680f4, LENGTH = 0x768170 - 0x7680f4
  PLACES (rx) : ORIGIN = 0x768188, LENGTH = 0x768584 - 0x768188
  AIM (rx) : ORIGIN = 0x768cd0, LENGTH = 0x768da0 - 0x768cd0
  AIM_AT (rx) : ORIGIN = 0x768da0, LENGTH = 0x769318 - 0x768da0
  A (rx) : ORIGIN = 0x769e84, LENGTH = 0x76a1d8 - 0x769e84
  C (rx) : ORIGIN = 0x76a4cc, LENGTH = 0x76a5fc - 0x76a4cc
  D (rx) : ORIGIN = 0x76a610, LENGTH = 0x76a768 - 0x76a610
  E (rx) : ORIGIN = 0x76a844, LENGTH = 0x76aab8 - 0x76a844
  F (rx) : ORIGIN = 0x76ab40, LENGTH = 0x76ac60 - 0x76ab40
  G (rx) : ORIGIN = 0x76ad3c, LENGTH = 0x76af94 - 0x76ad3c
  H (rx) : ORIGIN = 0x76b01c, LENGTH = 0x76b2d8 - 0x76b01c
  J (rx) : ORIGIN = 0x76b6e8, LENGTH = 0x76b8b4 - 0x76b6e8
  STOP_REACHED (rx) : ORIGIN = 0x76b900, LENGTH = 0x76b9ac - 0x76b900
  L (rx) : ORIGIN = 0x76ba24, LENGTH = 0x76be84 - 0x76ba24
  M (rx) : ORIGIN = 0x76beac, LENGTH = 0x76bfb0 - 0x76beac
  N (rx) : ORIGIN = 0x76c23c, LENGTH = 0x76c318 - 0x76c23c
  O (rx) : ORIGIN = 0x76c414, LENGTH = 0x76c51c - 0x76c414
  SAME_76A1D8 (rx) : ORIGIN = 0x76a1d8, LENGTH = 0x76a1ec - 0x76a1d8
  SWITCH_100 (rx) : ORIGIN = 0x76a1ec, LENGTH = 0x76a20c - 0x76a1ec
  NOTHING_76A20C (rx) : ORIGIN = 0x76a20c, LENGTH = 0x76a224 - 0x76a20c
  ZOOM (rx) : ORIGIN = 0x76a224, LENGTH = 0x76a244 - 0x76a224
  SAME_76A244 (rx) : ORIGIN = 0x76a244, LENGTH = 0x76a258 - 0x76a244
  NOTHING_76A258 (rx) : ORIGIN = 0x76a258, LENGTH = 0x76a270 - 0x76a258
  PLACE (rx) : ORIGIN = 0x76a270, LENGTH = 0x76a290 - 0x76a270
  SWITCH_104 (rx) : ORIGIN = 0x76a290, LENGTH = 0x76a2b0 - 0x76a290
  ALWAYS (rx) : ORIGIN = 0x76a2b0, LENGTH = 0x76a2c8 - 0x76a2b0
  SAME_76A2C8 (rx) : ORIGIN = 0x76a2c8, LENGTH = 0x76a2dc - 0x76a2c8
  APERTURE_NUMBER (rx) : ORIGIN = 0x76a2dc, LENGTH = 0x76a2f8 - 0x76a2dc
  NOTHING_76A2F8 (rx) : ORIGIN = 0x76a2f8, LENGTH = 0x76a310 - 0x76a2f8
  NOTHING_76A310 (rx) : ORIGIN = 0x76a310, LENGTH = 0x76a328 - 0x76a310
  APERTURE_INDEX (rx) : ORIGIN = 0x76a328, LENGTH = 0x76a348 - 0x76a328
  REPORT_START (rx) : ORIGIN = 0x76a3d8, LENGTH = 0x76a42c - 0x76a3d8
  FORGET_STATE (rx) : ORIGIN = 0x76a42c, LENGTH = 0x76a490 - 0x76a42c
  ABSENT (rx) : ORIGIN = 0x76a490, LENGTH = 0x76a4a8 - 0x76a490
  WAIT_FOR_REST (rx) : ORIGIN = 0x76a4a8, LENGTH = 0x76a4cc - 0x76a4a8
  SAME_76A5FC (rx) : ORIGIN = 0x76a5fc, LENGTH = 0x76a610 - 0x76a5fc
  READ_UNKNOWN (rx) : ORIGIN = 0x76a768, LENGTH = 0x76a844 - 0x76a768
  CLEAR (rx) : ORIGIN = 0x76aab8, LENGTH = 0x76ab40 - 0x76aab8
  READ_PLACE (rx) : ORIGIN = 0x76ac60, LENGTH = 0x76ad3c - 0x76ac60
  HOLD (rx) : ORIGIN = 0x76af94, LENGTH = 0x76b00c - 0x76af94
  HOLD_AGAIN (rx) : ORIGIN = 0x76b00c, LENGTH = 0x76b01c - 0x76b00c
  BEGIN (rx) : ORIGIN = 0x76b2d8, LENGTH = 0x76b3ac - 0x76b2d8
  CHANGE_RATE (rx) : ORIGIN = 0x76b3cc, LENGTH = 0x76b45c - 0x76b3cc
  FOCUS_GROUP (rx) : ORIGIN = 0x76b45c, LENGTH = 0x76b494 - 0x76b45c
  APERTURE_MOVES (rx) : ORIGIN = 0x76b494, LENGTH = 0x76b4b4 - 0x76b494
  APERTURE_GROUP (rx) : ORIGIN = 0x76b4b4, LENGTH = 0x76b4ec - 0x76b4b4
  ZOOM_GROUP (rx) : ORIGIN = 0x76b50c, LENGTH = 0x76b544 - 0x76b50c
  FOCUS_AT_RATE (rx) : ORIGIN = 0x76b564, LENGTH = 0x76b6e8 - 0x76b564
  FOCUS_MOVED_AT_ALL (rx) : ORIGIN = 0x76b8b4, LENGTH = 0x76b8e0 - 0x76b8b4
  APERTURE_MOVED_AT_ALL (rx) : ORIGIN = 0x76b9ac, LENGTH = 0x76b9d8 - 0x76b9ac
  ZOOM_MOVED_AT_ALL (rx) : ORIGIN = 0x76b9f8, LENGTH = 0x76ba24 - 0x76b9f8
  BEGAN (rx) : ORIGIN = 0x76be84, LENGTH = 0x76beac - 0x76be84
  FOCUS_SETTLED (rx) : ORIGIN = 0x76bfb0, LENGTH = 0x76c068 - 0x76bfb0
  FOCUS_MOVED (rx) : ORIGIN = 0x76c068, LENGTH = 0x76c16c - 0x76c068
  APERTURE_SETTLED (rx) : ORIGIN = 0x76c188, LENGTH = 0x76c23c - 0x76c188
  BEGIN_ZOOM (rx) : ORIGIN = 0x76c318, LENGTH = 0x76c328 - 0x76c318
  END_ZOOM (rx) : ORIGIN = 0x76c328, LENGTH = 0x76c338 - 0x76c328
  END_IRIS (rx) : ORIGIN = 0x76c338, LENGTH = 0x76c360 - 0x76c338
  BEGIN_IRIS (rx) : ORIGIN = 0x76c39c, LENGTH = 0x76c414 - 0x76c39c
  APERTURE_TO (rx) : ORIGIN = 0x76c51c, LENGTH = 0x76c8f4 - 0x76c51c
  FOCUS_7242 (rx) : ORIGIN = 0x76c8f4, LENGTH = 0x76ca68 - 0x76c8f4
  FOCUS_7241 (rx) : ORIGIN = 0x76ca68, LENGTH = 0x76cbf0 - 0x76ca68
  FOCUS_BY (rx) : ORIGIN = 0x76cbf0, LENGTH = 0x76ceb4 - 0x76cbf0
}

SECTIONS
{
  .whole : { KEEP(*(.text.xm1_lens_whole)) *(.text._RN*11whole_event*) } > WHOLE
  .by_distance : { KEEP(*(.text.xm1_lens_by_distance)) } > BY_DISTANCE
  .into_limits : { KEEP(*(.text.xm1_lens_into_limits)) } > INTO_LIMITS
  .to_second : { KEEP(*(.text.xm1_lens_to_second)) } > TO_SECOND
  .to_third : { KEEP(*(.text.xm1_lens_to_third)) } > TO_THIRD
  .at_rate : { KEEP(*(.text.xm1_lens_at_rate)) } > AT_RATE
  .to_first : { KEEP(*(.text.xm1_lens_to_first)) } > TO_FIRST
  .combined : { KEEP(*(.text.xm1_lens_combined)) } > COMBINED
  .span : { KEEP(*(.text.xm1_lens_span)) } > SPAN
  .task : { KEEP(*(.text.xm1_lens_control_task)) } > TASK
  .to_scale : { KEEP(*(.text.xm1_lens_to_scale)) } > TO_SCALE
  .focus_requests : { *(.text._RN*14focus_requests*) *(.text._RN*11focus_event*) *(.text._RN*4task*) } > FOCUS_REQUESTS
  .aim_at : { KEEP(*(.text.xm1_lens_aim_at)) *(.text._RN*3aim*) } > AIM_AT
  .along_event : { KEEP(*(.text.xm1_lens_along_event)) } > ALONG_EVENT
  .forget_along : { KEEP(*(.text.xm1_lens_forget_along)) } > FORGET_ALONG
  .along : { *(.text._RN*11along_event*) } > ALONG
  .start_new : { KEEP(*(.text.xm1_lens_start_new)) *(.text._RN*7reading*5began*) } > START_NEW
  .start_again : { KEEP(*(.text.xm1_lens_start_again)) *(.text._RN*9over_with*) } > START_AGAIN
  .start : { *(.text._RN*11start_event*) *(.text._RN*9place_now*) } > START
  .range : { *(.text._RN*5stock5range) } > RANGE
  .places : { *(.text._RN*17go_to_first_place*) *(.text._RN*11begin_start*) } > PLACES
  .same_76a1d8 : { KEEP(*(.text.xm1_lens_same_76a1d8)) } > SAME_76A1D8
  .switch_100 : { KEEP(*(.text.xm1_lens_switch_100)) } > SWITCH_100
  .nothing_76a20c : { KEEP(*(.text.xm1_lens_nothing_76a20c)) } > NOTHING_76A20C
  .zoom : { KEEP(*(.text.xm1_lens_zoom)) } > ZOOM
  .same_76a244 : { KEEP(*(.text.xm1_lens_same_76a244)) } > SAME_76A244
  .nothing_76a258 : { KEEP(*(.text.xm1_lens_nothing_76a258)) } > NOTHING_76A258
  .place : { KEEP(*(.text.xm1_lens_place)) } > PLACE
  .switch_104 : { KEEP(*(.text.xm1_lens_switch_104)) } > SWITCH_104
  .always : { KEEP(*(.text.xm1_lens_always)) } > ALWAYS
  .same_76a2c8 : { KEEP(*(.text.xm1_lens_same_76a2c8)) } > SAME_76A2C8
  .aperture_number : { KEEP(*(.text.xm1_lens_aperture_number)) } > APERTURE_NUMBER
  .nothing_76a2f8 : { KEEP(*(.text.xm1_lens_nothing_76a2f8)) } > NOTHING_76A2F8
  .nothing_76a310 : { KEEP(*(.text.xm1_lens_nothing_76a310)) } > NOTHING_76A310
  .aperture_index : { KEEP(*(.text.xm1_lens_aperture_index)) } > APERTURE_INDEX
  .report_start : { KEEP(*(.text.xm1_lens_report_start)) } > REPORT_START
  .forget_state : { KEEP(*(.text.xm1_lens_forget_state)) } > FORGET_STATE
  .absent : { KEEP(*(.text.xm1_lens_absent)) } > ABSENT
  .wait_for_rest : { KEEP(*(.text.xm1_lens_wait_for_rest)) } > WAIT_FOR_REST
  .same_76a5fc : { KEEP(*(.text.xm1_lens_same_76a5fc)) } > SAME_76A5FC
  .read_unknown : { KEEP(*(.text.xm1_lens_read_unknown)) } > READ_UNKNOWN
  .clear : { KEEP(*(.text.xm1_lens_clear)) } > CLEAR
  .read_place : { KEEP(*(.text.xm1_lens_read_place)) } > READ_PLACE
  .hold : { KEEP(*(.text.xm1_lens_hold)) } > HOLD
  .hold_again : { KEEP(*(.text.xm1_lens_hold_again)) } > HOLD_AGAIN
  .begin : { KEEP(*(.text.xm1_lens_begin)) } > BEGIN
  .change_rate : { KEEP(*(.text.xm1_lens_change_rate)) } > CHANGE_RATE
  .focus_group : { KEEP(*(.text.xm1_lens_focus_group)) } > FOCUS_GROUP
  .aperture_moves : { KEEP(*(.text.xm1_lens_aperture_moves)) } > APERTURE_MOVES
  .aperture_group : { KEEP(*(.text.xm1_lens_aperture_group)) } > APERTURE_GROUP
  .zoom_group : { KEEP(*(.text.xm1_lens_zoom_group)) } > ZOOM_GROUP
  .focus_at_rate : { KEEP(*(.text.xm1_lens_focus_at_rate)) } > FOCUS_AT_RATE
  .focus_moved_at_all : { KEEP(*(.text.xm1_lens_focus_moved_at_all)) } > FOCUS_MOVED_AT_ALL
  .aperture_moved_at_all : { KEEP(*(.text.xm1_lens_aperture_moved_at_all)) } > APERTURE_MOVED_AT_ALL
  .zoom_moved_at_all : { KEEP(*(.text.xm1_lens_zoom_moved_at_all)) } > ZOOM_MOVED_AT_ALL
  .stop_reached : { KEEP(*(.text.xm1_lens_stop_reached)) *(.text._RN*10read_place*) } > STOP_REACHED
  .began : { KEEP(*(.text.xm1_lens_began)) } > BEGAN
  .focus_settled : { KEEP(*(.text.xm1_lens_focus_settled)) } > FOCUS_SETTLED
  .focus_moved : { KEEP(*(.text.xm1_lens_focus_moved)) } > FOCUS_MOVED
  .aperture_settled : { KEEP(*(.text.xm1_lens_aperture_settled)) } > APERTURE_SETTLED
  .begin_zoom : { KEEP(*(.text.xm1_lens_begin_zoom)) } > BEGIN_ZOOM
  .end_zoom : { KEEP(*(.text.xm1_lens_end_zoom)) } > END_ZOOM
  .end_iris : { KEEP(*(.text.xm1_lens_end_iris)) } > END_IRIS
  .begin_iris : { KEEP(*(.text.xm1_lens_begin_iris)) } > BEGIN_IRIS
  .aperture_to : { KEEP(*(.text.xm1_lens_aperture_to)) *(.text._RN*8read_all*) *(.text._RN*6answer*) *(.text._RN*12read_unknown*) } > APERTURE_TO
  .focus_7242 : { KEEP(*(.text.xm1_lens_focus_7242)) *(.text._RN*5began) *(.text._RN*4iris) *(.text._RN*5stock4zoom) *(.text._RN*5stock8aperture) *(.text._RN*7command) } > FOCUS_7242
  .focus_7241 : { KEEP(*(.text.xm1_lens_focus_7241)) *(.text._RN*4late*) *(.text._RN*4keep*) *(.text._RN*10focus_late) *(.text._RN*10start_late) *(.text._RN*13aperture_late) *(.text._RN*11start_ended) *(.text._RN*14aperture_ended) } > FOCUS_7241
  .focus_by : { KEEP(*(.text.xm1_lens_focus_by)) *(.text._RN*16aperture_settled*) *(.text._RN*11change_rate*) *(.text._RN*5ended*) *(.text._RN*16forget_movements*) *(.text._RN*12stop_reached*) } > FOCUS_BY
  .in_l : { *(.text._RN*5focusB7*) } > L
  .in_h : { *(.text._RN*8apertureB7*) *(.text._RN*5close*) } > H
  .in_a : { *(.text._RN*8Services5order*) *(.text._RN*5begin*) } > A
  .in_e : { *(.text._RN*4over*) *(.text._RN*8take_pin*) *(.text._RN*10await_turn*) } > E
  .in_g : { *(.text._RN*11clear_state*) *(.text._RN*8Services3ask*) *(.text._RN*11focus_moved*) } > G
  .in_j : { *(.text._RN*5start*) } > J
  .in_d : { *(.text._RN*13read_switches*) *(.text._RN*13focus_settled*) *(.text._RN*5stock5place) *(.text._RN*8answered) } > D
  .in_f : { *(.text._RN*12take_unknown*) *(.text._RN*3one*) } > F
  .in_c : { *(.text._RN*7unknown*) *(.text._RN*8switches*) *(.text._RN*13take_aperture*) } > C
  .in_n : { *(.text._RN*4holdB*) *(.text._RI*4keepKj2*) *(.text._RN*11focus_ended) } > N
  .in_o : { *(.text._RN*3mem6memset*) *(.text._RI*4keepKj3*) *(.text._RN*16aperture_at_rest) } > O
  .scale_actions : { *(.text._RN*5drive*3armB*) *(.text._RN*13started_again*) *(.text._RN*7arrived*) *(.text._RN*13iris_answered) } > SCALE_ACTIONS
  .rest : { *(.text .text.* .rodata .rodata.*) } > FIRST_ACTIONS
  .forbidden : { *(.data .data.* .bss .bss.* COMMON) } > M
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) *(.ARM.attributes) *(.note*) *(.comment*) *(.debug*) *(.llvm_addrsig) }
}

ASSERT(xm1_lens_by_distance == 0x75f078, "by_distance moved")
ASSERT(xm1_lens_into_limits == 0x75f1e4, "into_limits moved")
ASSERT(xm1_lens_to_second == 0x75f300, "to_second moved")
ASSERT(xm1_lens_to_third == 0x75f3f4, "to_third moved")
ASSERT(xm1_lens_at_rate == 0x75f4ec, "at_rate moved")
ASSERT(xm1_lens_to_first == 0x75f7a8, "to_first moved")
ASSERT(xm1_lens_to_scale == 0x75fcd0, "to_scale moved")
ASSERT(xm1_lens_aim_at == 0x768da0, "aim_at moved")
ASSERT(xm1_lens_whole == 0x75e838, "whole moved")
ASSERT(xm1_lens_combined == 0x75fad4, "combined moved")
ASSERT(xm1_lens_span == 0x75fc50, "span moved")
ASSERT(xm1_lens_control_task == 0x75fe54, "the task moved")
ASSERT(xm1_lens_along_event == 0x766228, "along_event moved")
ASSERT(xm1_lens_forget_along == 0x76631c, "forget_along moved")
ASSERT(xm1_lens_start_new == 0x75f680, "start_new moved")
ASSERT(xm1_lens_start_again == 0x75f728, "start_again moved")
ASSERT(xm1_lens_same_76a1d8 == 0x76a1d8, "same_76a1d8 moved")
ASSERT(xm1_lens_switch_100 == 0x76a1ec, "switch_100 moved")
ASSERT(xm1_lens_nothing_76a20c == 0x76a20c, "nothing_76a20c moved")
ASSERT(xm1_lens_zoom == 0x76a224, "zoom moved")
ASSERT(xm1_lens_same_76a244 == 0x76a244, "same_76a244 moved")
ASSERT(xm1_lens_nothing_76a258 == 0x76a258, "nothing_76a258 moved")
ASSERT(xm1_lens_place == 0x76a270, "place moved")
ASSERT(xm1_lens_switch_104 == 0x76a290, "switch_104 moved")
ASSERT(xm1_lens_always == 0x76a2b0, "always moved")
ASSERT(xm1_lens_same_76a2c8 == 0x76a2c8, "same_76a2c8 moved")
ASSERT(xm1_lens_aperture_number == 0x76a2dc, "aperture_number moved")
ASSERT(xm1_lens_nothing_76a2f8 == 0x76a2f8, "nothing_76a2f8 moved")
ASSERT(xm1_lens_nothing_76a310 == 0x76a310, "nothing_76a310 moved")
ASSERT(xm1_lens_aperture_index == 0x76a328, "aperture_index moved")
ASSERT(xm1_lens_report_start == 0x76a3d8, "report_start moved")
ASSERT(xm1_lens_forget_state == 0x76a42c, "forget_state moved")
ASSERT(xm1_lens_absent == 0x76a490, "absent moved")
ASSERT(xm1_lens_wait_for_rest == 0x76a4a8, "wait_for_rest moved")
ASSERT(xm1_lens_same_76a5fc == 0x76a5fc, "same_76a5fc moved")
ASSERT(xm1_lens_read_unknown == 0x76a768, "read_unknown moved")
ASSERT(xm1_lens_clear == 0x76aab8, "clear moved")
ASSERT(xm1_lens_read_place == 0x76ac60, "read_place moved")
ASSERT(xm1_lens_hold == 0x76af94, "hold moved")
ASSERT(xm1_lens_hold_again == 0x76b00c, "hold_again moved")
ASSERT(xm1_lens_begin == 0x76b2d8, "begin moved")
ASSERT(xm1_lens_change_rate == 0x76b3cc, "change_rate moved")
ASSERT(xm1_lens_focus_group == 0x76b45c, "focus_group moved")
ASSERT(xm1_lens_aperture_moves == 0x76b494, "aperture_moves moved")
ASSERT(xm1_lens_aperture_group == 0x76b4b4, "aperture_group moved")
ASSERT(xm1_lens_zoom_group == 0x76b50c, "zoom_group moved")
ASSERT(xm1_lens_focus_at_rate == 0x76b564, "focus_at_rate moved")
ASSERT(xm1_lens_focus_moved_at_all == 0x76b8b4, "focus_moved_at_all moved")
ASSERT(xm1_lens_aperture_moved_at_all == 0x76b9ac, "aperture_moved_at_all moved")
ASSERT(xm1_lens_zoom_moved_at_all == 0x76b9f8, "zoom_moved_at_all moved")
ASSERT(xm1_lens_stop_reached == 0x76b900, "stop_reached moved")
ASSERT(xm1_lens_began == 0x76be84, "began moved")
ASSERT(xm1_lens_focus_settled == 0x76bfb0, "focus_settled moved")
ASSERT(xm1_lens_focus_moved == 0x76c068, "focus_moved moved")
ASSERT(xm1_lens_aperture_settled == 0x76c188, "aperture_settled moved")
ASSERT(xm1_lens_begin_zoom == 0x76c318, "begin_zoom moved")
ASSERT(xm1_lens_end_zoom == 0x76c328, "end_zoom moved")
ASSERT(xm1_lens_end_iris == 0x76c338, "end_iris moved")
ASSERT(xm1_lens_begin_iris == 0x76c39c, "begin_iris moved")
ASSERT(xm1_lens_aperture_to == 0x76c51c, "aperture_to moved")
ASSERT(xm1_lens_focus_7242 == 0x76c8f4, "focus_7242 moved")
ASSERT(xm1_lens_focus_7241 == 0x76ca68, "focus_7241 moved")
ASSERT(xm1_lens_focus_by == 0x76cbf0, "focus_by moved")
ASSERT(SIZEOF(.forbidden) == 0, "initialized or unplaced writable data")
