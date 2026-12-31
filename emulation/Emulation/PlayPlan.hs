-- | The `camera read-ram` windows read after PLAY: an owned image's plan by name, or those of a plan file.
module Emulation.PlayPlan
  ( PlayPlan (..)
  , Browsing (..)
  , parsePlan
  , playWindows
  , firstRefusal
  ) where

import Data.Word (Word32)
import Replacement.RootTask.GuardWindows (guardWindows)
import Replacement.RootTask.ReadRam (Window (..))

data PlayPlan = Kd1 | Kd2 | Rt1 | App1a | App1b | Pl1 | Fb1 | Pl2 | Root1 | Kd3a | Kd3b | Kd4a | Log | Kd4b | Sp1 | Adc1 | Clk1 | In1 | Fb3 | Listed [Window] deriving (Eq, Show)

parsePlan :: String -> Maybe PlayPlan
parsePlan name = case name of
  "kd1" -> Just Kd1
  "kd2" -> Just Kd2
  "rt1" -> Just Rt1
  "app1a" -> Just App1a
  "app1b" -> Just App1b
  "pl1" -> Just Pl1
  "fb1" -> Just Fb1
  "pl2" -> Just Pl2
  "root1" -> Just Root1
  "kd3a" -> Just Kd3a
  "kd3b" -> Just Kd3b
  "kd4a" -> Just Kd4a
  "log" -> Just Log
  "kd4b" -> Just Kd4b
  "sp1" -> Just Sp1
  "adc1" -> Just Adc1
  "clk1" -> Just Clk1
  "in1" -> Just In1
  "fb3" -> Just Fb3
  _ -> Nothing

-- | Whether a key opened another photo after the first.
data Browsing = FirstPhotoOnly | AnotherPhoto deriving (Eq, Show)

-- | Word 6 of the file receipt, `xm1_file_service::cold_receipt::Refusal`: 9 once a third open finds no row.
firstRefusal :: Browsing -> Word32
firstRefusal FirstPhotoOnly = 0
firstRefusal AnotherPhoto = 9

-- | The windows in read order. @receipt@ is the 96-byte file receipt's cached address.
playWindows :: PlayPlan -> Word32 -> [Window]
playWindows (Listed windows) _ = windows
playWindows plan receipt =
  [ Window 0x40aca400 32 "fixed boot header"
  , Window (alias + 12) 84 "PLAY terminal generations before snapshot"
  , Window alias 96 "owned PLAY snapshot"
  , Window (alias + 8) 88 "PLAY terminal generations after snapshot"
  -- `xm1_trace_wire` pages, `[BASE, BASE + WINDOW_BYTES)` through the uncached alias.
  , Window 0x40b1e000 0x88 "owned flag counters"
  , Window 0x40b20000 0xec "owned helper counters"
  , Window 0x40b20100 0x18 "owned own-first counters"
  , Window 0x40b20200 0xb8 "owned task-service counters"
  , Window 0x40b20300 0x78 "owned task lifecycle counters"
  , Window 0x40b20500 0x84 "owned cyclic handler counters"
  -- `core1_regions` `BASE + SETTLED`, `RECORD_BYTES`; then `[SEEN, BYTES)` and core 1's `witness::page::check` block.
  , Window 0x40a5b040 0x80 "core-1 MPU regions, settled record"
  ] ++ case plan of
    Kd1 -> [ Window 0x40a5b0c0 0x30 "core-1 MPU regions, settled sample log", Window 0x40b20600 0x80 "witness core-0 block" ]
    Kd2 -> guardedWindows (Window 0x40a5b0c0 0x30 "core-1 MPU regions, settled sample log") 0xb0
    Rt1 -> checkedWindows
    App1a -> routedWindows
    App1b -> settingsWindows
    Pl1 -> timeWindows
    Fb1 -> timeWindows ++ [ Window 0x40aecf4c 4 "owned sector read's failures" ]
    Pl2 -> startUpWindows
    Kd3a -> startUpWindows ++ domainBWindows
    Kd3b -> schedulerWindows
    Kd4a -> interruptWindows
    Log -> logWindows
    Kd4b -> bothInterruptWindows
    Sp1 -> bothInterruptWindows ++ take 1 driverWindows
    Adc1 -> bothInterruptWindows ++ take 2 driverWindows
    Clk1 -> bothInterruptWindows ++ take 3 driverWindows
    In1 -> bothInterruptWindows ++ driverWindows
    Fb3 -> bothInterruptWindows ++ driverWindows ++ [ Window 0x40aecf5c 4 "owned sector write's failures" ]
    Root1 -> routedWindows ++ rootWindows ++
      -- Stock's boot records: loader A's log and clock page, the bad-block list and the lens power flag.
      [ Window 0x400a0000 192 "pad inputs and boot logs", Window 0x400a00c0 136 "clock status, conversions, lens power flag"
      , Window 0x00004310 84 "bad-block count and list", Window 0x0061c188 4 "image 4's bad-block pointer"
      , Window 0x008e1f5c 4 "lens driver's power flag" ]
  where alias = receipt + 0x40000000

bothInterruptWindows :: [Window]
bothInterruptWindows = logWindows ++
  [ Window 0x40b20f00 0xc0 "domain A's interrupt-control counters", Window 0x400544fc 4 "core 0's enters without a handler" ]

-- | One window each for the serial port, the converter and the clocks, then three for the keys and dials.
driverWindows :: [Window]
driverWindows =
  [ Window 0x409c2694 16 "serial ports' longest waits", Window 0x00943248 8 "converter's first round", Window 0x409c1e30 24 "clock waits"
  -- 412 bytes in two requests; then Task 37's stack from 1,280 to 1,032 bytes below its top.
  , Window 0x0091690c 248 "keys and dials, first 248 bytes", Window 0x00916a04 164 "keys and dials, rest"
  , Window 0x00a18d00 248 "Task 37's stack" ]

startUpWindows :: [Window]
startUpWindows = timeWindows ++
  [ Window 0x40aecf4c 4 "owned sector read's failures", Window 0x40955180 32 "start-up steps, delay and message counters" ]

timeWindows :: [Window]
timeWindows = settingsWindows ++
  [ Window 0x40955160 16 "owned timer counters", Window 0x4096e97c 4 "timer interrupt count"
  , Window 0x40054770 4 "core 0's kernel clock", Window 0x400e4730 4 "core 1's kernel clock" ]

settingsWindows :: [Window]
settingsWindows = routedWindows ++ rootWindows ++
      -- The settings bank, its saved header, area 3's live record, and the record store's registration state, which holds
      -- 0x89f8f0 and 0x89f9c0.
      [ Window 0x0096cc64 248 "settings bank, first 248 bytes", Window 0x0096cd5c 202 "settings bank, rest"
      , Window 0x409c281c 32 "settings header", Window 0x0089f834 56 "area-3 live record"
      , Window 0x0089f8b4 248 "record store state, first 248 bytes", Window 0x0089f9ac 188 "record store state, rest"
      , Window 0x008e0080 12 "record store cache tags"
      -- Its header is the same with and without the boot failure codes.
      , Window 0x00002028 4 "boot record 1, core 0's wait for core 1" ]

rootWindows :: [Window]
rootWindows =
  [ Window 0x00bf19bc 68 "Root's image CRC and record", Window 0x400df0d8 68 "domain B's exception record"
  , Window 0x4169d374 12 "Task 43's last message" ]

-- | RT1's windows with the loader's receipt and the routing session.
routedWindows :: [Window]
routedWindows = checkedWindows ++
      -- `__resident_boundary_receipt_start`, 384 bytes in two requests; the media task's routing session.
      [ Window 0x40acf7a0 248 "start-up loader receipt, first 248 bytes", Window 0x40acf898 136 "start-up loader receipt, rest"
      , Window 0x4091027c 128 "media routing session" ]

-- | The windows of KD2 with the runtime-helper check.
checkedWindows :: [Window]
checkedWindows = guardedWindows (Window 0x40a5b0c0 (0x30 + 0x24) "core-1 MPU regions, settled sample log, and helper check") 0xd4

-- | KD2's windows from the settled sample log on; the witness page's `WINDOW_BYTES` exceeds one request, so its length is
-- `witness::page::core0::BYTES`.
guardedWindows :: Window -> Int -> [Window]
guardedWindows sampleLog blockBytes =
  [ sampleLog
  , Window 0x40b20600 blockBytes "witness core-0 block"
  , Window 0x40b20400 0x20 "owned task-record counters"
  , Window 0x40b20a00 0x38 "owned dispatcher counters"
  , Window 0x40b20b00 0x50 "owned scheduler-core counters" ]
  ++ guardWindows

-- | KD4a's windows: a page of `interrupt_progress` starts with its first word and holds a block for each loader. Stock counts
-- the enters without a handler itself.
interruptWindows :: [Window]
interruptWindows = schedulerWindows ++
  [ Window 0x40b24f00 0xc0 "domain B's interrupt-control counters", Window 0x400e44bc 4 "core 1's enters without a handler"
  -- `closed-requests.ld`'s counts, below KD4a.
  , Window 0x013eb3f8 24 "CL1 refusal counts: search, network, service, key checks, last request, its caller" ]

-- | The log and mailbox services: both loaders' `xm1_log_start`, then `log.rs`'s `ENABLED` and ring headers, and the shared ring's
-- first records.
logWindows :: [Window]
logWindows = interruptWindows ++
  [ Window 0x40041354 88 "loader A's log start, code", Window 0x400d1354 88 "loader B's log start, code"
  , Window 0x4004f25c 4 "loader A's log is on", Window 0x400df21c 4 "loader B's log is on"
  , Window 0x40063460 52 "core 0's log header", Window 0x400f3420 52 "core 1's log header"
  , Window 0x400a0800 52 "shared log header", Window 0x400a0834 248 "shared log, first records" ]

-- | KD3b's windows.
schedulerWindows :: [Window]
schedulerWindows = startUpWindows ++ domainBWindows ++
  [ Window 0x40b24d00 0x50 "domain B's scheduler-core counters", Window 0x40b24e00 0x38 "domain B's dispatcher counters" ]

-- | Core 1's witness block, `witness::page::watch::BYTES` with the frame core 0's watch sent, and
-- `xm1_trace_wire::domain_b_progress`' pages.
domainBWindows :: [Window]
domainBWindows =
  [ Window 0x40b20700 0xb0 "witness core-1 block"
  , Window 0x40b24600 0xec "domain B's helper counters"
  , Window 0x40b24800 0xb8 "domain B's task-service counters"
  , Window 0x40b24900 0x78 "domain B's task lifecycle counters"
  , Window 0x40b24a00 0x88 "domain B's task-record counters, both cores, and pool-create divergences"
  , Window 0x40b24b00 0x84 "domain B's cyclic handler counters, core 0"
  , Window 0x40b24c00 0x84 "domain B's cyclic handler counters, core 1" ]
