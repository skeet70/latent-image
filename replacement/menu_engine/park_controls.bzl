"""The unit halt's park controls on the fixed bank: name -> the engine adapter's cfgs. None ships.

Each control has an adapter (//replacement/menu_engine:adapter-fixed-bank-park-control-NAME), the render adapter over
it (//replacement/render_adapter:arm-frame-fixed-bank-park-control-NAME) and the bank -park-control-NAME
(replacement/saclac/bank.bzl).
"""

PARK_CONTROLS = {
    # The engine halts on task 1 at the first menu MoveDown (argument `PARK`).
    "menu-down": ["rb_park_control_menu_down"],
    # The engine panics on task 1 at the first MoveDown.
    "task-panic": ["rb_park_control_task_panic"],
    # The menu-down halt, whose park's sleep panics: a panic from a task already in the terminal path.
    "sleep-panic": ["rb_park_control_menu_down", "rb_park_control_sleep_panic"],
    # MoveDown arms domain A's next handler-form flag set on the handler stack to panic (the bank also links
    # //replacement/rtos_objects:objects-bank-a-handler-panic).
    "handler-panic": ["rb_park_control_handler_panic"],
}
