{-# LANGUAGE OverloadedStrings #-}
-- | The C1 read plan, also the freeze plan: one `read-ram` window list from an image's `llvm-nm`
-- symbols (the fixed-image stager's input), ordered by value because a body read can stop partway.
module Replacement.Trace.Plan
  ( Role (..), Window (..), PlanScope (..)
  , maxWindowBytes, maxRequests, flagAddress, heapBreakAddress, bootLogAddress, bootLogBytes, bootLogControlAddress, task1StackLowAddress, task1StackLowBytes, task1StackFill
  , logStoreAddress, logStoreHeaderBytes, logStoreBytes, tickAddress, haltSymbols, optionalHaltSymbols, lensWindows, lensComWindows, autoPowerOffCells, strobeStateAddress
  , dispatchTablesAddress, dispatchTablesBytes, actionTableBases, secondTableBases, saclacActionCounts
  , modalActionPointers, modalActionTables
  , planWindows, resumePlan, renderPlan, renderRows, parsePlan
  ) where

import Control.Monad (forM, unless, when)
import Data.Aeson (Value, eitherDecodeStrict', encode, object, withObject, (.:), (.=))
import Data.Aeson.Types (parseEither)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (sortOn)
import Data.Char (isHexDigit)
import Data.Word (Word32)
import qualified FujiAF.FirstStage as F
import Numeric (readHex, showHex)
import Replacement.Trace.Layout
import Replacement.Trace.LiveView (LiveWindow (..), liveViewWindows)

-- | `read-ram`'s limits (transport/README.md `read-ram`; FujiAF.ReadRam `readRamRequestLength`
-- and `readRamRequestCap`): one request per window of at most 248 bytes, 2,032 requests a run.
maxWindowBytes, maxRequests :: Int
maxWindowBytes = 248
maxRequests = 2032

flagAddress, heapBreakAddress, bootLogAddress, bootLogControlAddress, logStoreAddress, tickAddress, task1StackLowAddress :: Word32
flagAddress = 0x0061c008
heapBreakAddress = 0x00829a08
bootLogAddress = 0x400a0040
bootLogControlAddress = 0x400042e4
logStoreAddress = 0x400a0800
tickAddress = 0x400c0800
-- | The low end of task 1's stack, kept for stock callees: a tripwire read at every stop. Task 1's
-- stack in the composed images is [0xa4b200, 0xa4be00) (stock [0xa4c200, 0xa4ce00); the composed
-- images add task 0x1a's stack above it), from kernel0's g_task_definitions[0] (0x4005beac) and
-- the kernel_create_task request (id 1, entry 0x00c22f60); fixed per image build (HandlerStack,
-- -c1 ec024d8f4). Below it lies task 0x50's stack, whose top frames are live.
task1StackLowAddress = 0x00a4b200

task1StackLowBytes :: Int
task1StackLowBytes = 0x400

-- | Task 1's stack is patterned with its id byte, 0x01, before kernel_create_task (HandlerStack);
-- Nothing would make every decode use the first-stop baseline.
task1StackFill :: Maybe Word32
task1StackFill = Just 0x01010101

bootLogBytes, logStoreHeaderBytes, logStoreBytes :: Int
bootLogBytes = 0xa0
logStoreHeaderBytes = 0x34
logStoreBytes = 0x1fff4

-- | Stock's strobe charger state halfword (machine 0 of the table dispatcher 0x6b21e0, table
-- 0x7cb868; x70view c44204c8c1): 8 after a trickle poll read the charge done (one-shot stop timer
-- armed), 9 trickling and 10 paused with the charge not done. The decoder names each read's charge
-- label from it.
strobeStateAddress :: Word32
strobeStateAddress = 0x0096b56c

-- | saclac's 37 machines: machine m's action table base is the word at `actionTableBases + 4m`, its
-- two-word second table's at `secondTableBases + 4m` (replacement/saclac/src/stock.rs on
-- agent/C1Variant cc558ab04; PowerBoundaryCensus saclac-machines.md section 0). The bases and all
-- 74 tables lie in [0xf10808, 0xf14668) of image 5 (id5-00bf1a00.bin sha256 3cd501c0..., read here).
actionTableBases, secondTableBases, dispatchTablesAddress :: Word32
actionTableBases = 0x00f133ec
secondTableBases = 0x00f12074
dispatchTablesAddress = 0x00f10808

dispatchTablesBytes :: Int
dispatchTablesBytes = 0xf14668 - 0xf10808

-- | Each machine's action-table word count, `SACLAC_ACTION_COUNTS` (stock.rs:177 on agent/C1Variant
-- cc558ab04, from the tables' bytes); census entry `(m, i)` is their sum below m plus i, second
-- entry `(m, j)` is 887 + 2m + j.
saclacActionCounts :: [Int]
saclacActionCounts =
  [ 46, 26, 13, 35, 8, 12, 11, 15, 45, 24, 12, 57, 95, 25, 13, 9, 14, 49, 17, 13, 8, 7, 33, 43, 16, 8, 55
  , 24, 33, 13, 13, 14, 19, 16, 27, 11, 8 ]

-- | The modal dispatcher's action pointers (`rb_modal_dispatch`, replacement/modal_runtime/src/lib.rs
-- ACTION_POINTERS): controller c's action table base is the word at 0xcfe2a8 + 4c, 174 words.
modalActionPointers :: Word32
modalActionPointers = 0x00cfe2a8

-- | Each modal controller's action table (base, words), read from image 5 (id5-00bf1a00.bin sha256
-- 3cd501c0...): the base is word c of `modalActionPointers`, the extent runs to the next
-- dispatcher-table, root or width anchor (the fence rule of ControllerManifestMain.hs on
-- agent/C1Variant); for every controller it equals one more than the largest action slot its
-- cells name. Census entry `(c, i)` is 961 plus the counts below c plus i.
modalActionTables :: [(Word32, Int)]
modalActionTables =
  [ (0x00cd730c, 106), (0x00cd7ccc, 5), (0x00cfe21c, 6), (0x00cd85fc, 5), (0x00cdcbe0, 6), (0x00ce06d0, 7)
  , (0x00d00e74, 5), (0x00d07538, 5), (0x00cd0c88, 10), (0x00cf4ef8, 5), (0x00cf4ed0, 10), (0x00cd7f7c, 12)
  , (0x00cf57e8, 46), (0x00d02e18, 6), (0x00cd5e48, 12), (0x00cdc81c, 10), (0x00d090d8, 8), (0x00cdcb44, 9)
  , (0x00d00ef8, 16), (0x00cf6ba0, 40), (0x00cea17c, 8), (0x00cd7c58, 9), (0x00d04ce0, 10), (0x00ce4cb4, 69)
  , (0x00cf6c40, 21), (0x00cfe16c, 10), (0x00d03db8, 19), (0x00ce6040, 20), (0x00cf4ac0, 9), (0x00d04034, 9)
  , (0x00d01034, 205), (0x00ce02b4, 152), (0x00cf3e38, 15), (0x00d04bb0, 4), (0x00ce5f60, 7), (0x00cf67c8, 6)
  , (0x00cd761c, 5), (0x00ce5cd0, 4), (0x00d045dc, 4), (0x00ce7eb8, 3), (0x00cf4c78, 3), (0x00d04748, 9)
  , (0x00ce7ec4, 5), (0x00ce63c4, 4), (0x00cf504c, 4), (0x00ce6198, 4), (0x00cd5e30, 6), (0x00cd7c84, 4)
  , (0x00ce4c34, 4), (0x00cfe234, 29), (0x00d09050, 27), (0x00ce4b94, 38), (0x00cfea40, 43), (0x00cfe960, 15)
  , (0x00cea158, 9), (0x00cd5fd4, 6), (0x00cf3c48, 8), (0x00cd5698, 404), (0x00cdc844, 42), (0x00cea638, 42)
  , (0x00cf6950, 73), (0x00d048e4, 52), (0x00cd7bd4, 31), (0x00cf4e3c, 25), (0x00d01380, 95), (0x00cfe0bc, 44)
  , (0x00ce7d14, 41), (0x00cf662c, 32), (0x00d03e54, 42), (0x00cd74b4, 80), (0x00ce4df0, 33), (0x00cf4938, 88)
  , (0x00d01010, 3), (0x00cf4eb0, 4), (0x00d0150c, 501), (0x00d04080, 299), (0x00cd7ff8, 218), (0x00d073c4, 27)
  , (0x00cd83f0, 69), (0x00cf3dbc, 7), (0x00cdc3a8, 174), (0x00cf6a98, 64), (0x00d049fc, 58), (0x00ce4b24, 26)
  , (0x00cf4630, 52), (0x00cfe65c, 39), (0x00d074e4, 21), (0x00cdc2d8, 50), (0x00cdcb70, 26), (0x00cf4be4, 37)
  , (0x00cd7630, 71), (0x00d04c10, 24), (0x00cd7ce0, 23), (0x00cfe9a4, 28), (0x00cf4c8c, 14), (0x00d01ce8, 17)
  , (0x00cd5cf8, 25), (0x00cd5d6c, 45), (0x00cd7f34, 16), (0x00cf48f8, 6), (0x00cd7894, 63), (0x00cf4d38, 56)
  , (0x00cdf944, 16), (0x00ce6098, 14), (0x00cd7754, 55), (0x00cf4584, 37), (0x00ce5b70, 80), (0x00cfe070, 17)
  , (0x00cf6f30, 5), (0x00d04c78, 7), (0x00d03e1c, 12), (0x00ce051c, 109), (0x00d07438, 43), (0x00cf4aec, 51)
  , (0x00cd8504, 14), (0x00cfe570, 59), (0x00cd7b88, 17), (0x00d09014, 11), (0x00d04ca4, 11), (0x00d045f4, 83)
  , (0x00ce60d8, 46), (0x00cf5070, 61), (0x00d090bc, 5), (0x00cf4484, 30), (0x00cfe19c, 32), (0x00cf4cc4, 29)
  , (0x00cdca10, 9), (0x00ce5f08, 22), (0x00cdca34, 53), (0x00cf6a7c, 7), (0x00d04b7c, 13), (0x00cd72a8, 25)
  , (0x00cf4ec0, 4), (0x00cf3dd8, 24), (0x00ce5cb0, 8), (0x00cf4bb8, 11), (0x00ce5f84, 47), (0x00ce7ed8, 64)
  , (0x00ce63d4, 6), (0x00cf505c, 5), (0x00cf4e28, 5), (0x00d03f04, 6), (0x00cd63c4, 21), (0x00cfea1c, 9)
  , (0x00cfe710, 50), (0x00cdc6b0, 21), (0x00d0331c, 9), (0x00d03f2c, 48), (0x00d03e04, 6), (0x00cf68f0, 9)
  , (0x00d01000, 4), (0x00cea138, 4), (0x00cfe6f8, 6), (0x00cd1a94, 16), (0x00cf48a0, 14), (0x00cea19c, 7)
  , (0x00cfe7d8, 98), (0x00d0452c, 44), (0x00cdcd58, 27), (0x00d07584, 37), (0x00cd4430, 9), (0x00cdcb08, 15)
  , (0x00cf68a0, 4), (0x00cdc8ec, 73), (0x00cf68b8, 14), (0x00cd50bc, 5), (0x00ce4c54, 21), (0x00d0400c, 10)
  , (0x00d04060, 4), (0x00cd7874, 4), (0x00ce5d88, 4), (0x00cf4524, 22), (0x00cf3c68, 37), (0x00cd7fac, 15) ]

-- | The modal pointers and tables as contiguous runs, in address order.
modalRuns :: [(Word32, Int)]
modalRuns = foldr join [] (sortOn fst ((modalActionPointers, 4 * length modalActionTables) : [(base, 4 * n) | (base, n) <- modalActionTables]))
  where
    join (a, n) ((b, m) : rest) | a + fromIntegral n == b = (a, n + m) : rest
    join run rest = run : rest

data Role
  = Flag | TraceHead | Refusals | Exceptions | Task1StackLow | Lens String | LensCom String | LiveView Int String | RootCycles Int | ScanoutCommits Int Int | BankRecord | HaltRecord String | HeapBreak | AutoPowerOff String | Counters Int | Census | KeepFirst Int
  | Wrapping Int | StatusAgain | BootLogControl | BootLog | DispatchTables | ModalTables | LogHeader | Tick | StrobeState | LogSlots
  deriving (Eq, Show)

-- | The 30 s auto power-off override's inputs, each read as its word: the override is armed when
-- [0x956b8c] == 1, [0x9500ec] == 3 and the byte [0x96b465] != 1 (FUN_00d0bf78, exact C at x70view
-- c44204c8c1 tu_00d0b9d0.c:206; HaltReach): name, word address, purpose.
autoPowerOffCells :: [(String, Word32, String)]
autoPowerOffCells =
  [ ("0x956b8c", 0x00956b8c, "auto power-off override input word 0x956b8c (armed when 1; FUN_00d0bf78, x70view c44204c8c1 tu_00d0b9d0.c:206; HaltReach)")
  , ("0x9500ec", 0x009500ec, "auto power-off override input word 0x9500ec (armed when 3; FUN_00d0bf78, x70view c44204c8c1 tu_00d0b9d0.c:206; HaltReach)")
  , ("0x96b465", 0x0096b464, "auto power-off override input byte 0x96b465, read as the word 0x96b464 (armed when not 1; FUN_00d0bf78, x70view c44204c8c1 tu_00d0b9d0.c:206; HaltReach)") ]

-- | What the S1 lens interlock and its inputs saw (C1Lens lens-predicate.md; x70view c44204c8c1):
-- name, address, bytes, purpose.
lensWindows :: [(String, Word32, Int, String)]
lensWindows =
  [ ("bf54", 0x009504d4, 4, "lens word 0x009504d4 (frame 0x00944580+0xbf54): the S1 interlock reads it, 1 = lens attached (bytes 0xd25144..0xd2517c; writer 0x634b1c exact C, x70view c44204c8c1; C1Lens lens-predicate.md)")
  , ("bf88", 0x00950508, 4, "lens word 0x00950508 (frame+0xbf88), the interlock's second word (bytes 0xd25144..0xd2517c; writer 0x634ed8 exact C, x70view c44204c8c1; C1Lens lens-predicate.md)")
  , ("ui-flags", 0x0094f8bc, 4, "UI flag word 0x0094f8bc: bit 24 = notification 0x38, lens detected (set 0x6329c4, clear 0x632a00, bytes; x70view c44204c8c1; C1Lens lens-predicate.md)")
  , ("lens-driver", 0x0095e1d0, 12, "lens driver block 0x0095e1d0: +4 attach word, stored only by the retained lens driver (0x6c1f00, 0x6c2460, 0x6c2868, 0x6c28c0, 0x6c2968, bytes; C1Lens lens-predicate.md)")
  , ("detect-input", 0x00828230, 4, "input row 0x0082821c (code 0x38, GPIO port 0 bit 4) +0x14: debounce, debounced lens detect (+0x15, 1 = detected, writer 0x6a1238), latest and previous samples (C1Lens lens-predicate.md)") ]

-- | Lens communication (queue 98, task 0x6b9c68; x70view c44204c8c1 tu_006b7a8c.c, bytes): its
-- state words, the last message it received and its link transfer queue. State 2 (link open) is
-- entered only from state 1 by a received 0x7200, which C1's lens guard (site 0x0398) refuses. With
-- them, the words after the UI's startup mode, which gate the firmware-update screen, the only way
-- to UI machine 46's 0x7200 producer; the mode itself, 0x9500ec, is the auto power-off cell's
-- window (read-ram names a capture by address, so no second window starts there): name, address,
-- bytes, purpose.
lensComWindows :: [(String, Word32, Int, String)]
lensComWindows =
  [ ("state", 0x00973760, 16, "lens communication state 0x973760 and previous states +4/+8/+0xc: 1 local answers, 2 link open (machine 0x6b9b8c writes them; create 0x6bd9cc stores 1; bytes)")
  , ("message", 0x0091a548, 4, "lens communication's last received message header 0x91a548: opcode halfword, sender byte, queue byte (receive at 0x6b9c98; bytes)")
  , ("transfer", 0x009738b8, 12, "lens link transfer queue 0x9738b8: head, tail, count (filled only in state 2: 0x6b99a4; bytes)")
  , ("startup-mode", 0x009500f0, 12, "UI startup mode's two previous modes 0x9500f0 and the pending mode 0x9500f8 (frame 0x00944580+0xbb70..0xbb78; ui_frame_set_bf10, exact C, x70view c44204c8c1): 8 is the firmware-update screen") ]

data Window = Window
  { windowIndex :: Int, windowAddress :: Word32, windowBytes :: Int, windowPurpose :: String, windowRole :: Role }
  deriving (Eq, Show)

-- | `PlanMinimal` reads only what the host cannot know from the booted image: no stock tables, and
-- of the log store only its header and tick. `PlanFull` adds the census tables, so the decoder can
-- check them against the image, and the whole log store.
data PlanScope = PlanMinimal | PlanFull deriving (Eq, Show)

-- | The bank's existing halt and frame records and their evidence.
haltSymbols :: [(String, String)]
haltSymbols =
  [ ("rb_unit_halt_record", "RBHL magic, entry, class, argument, return (replacement/menu_engine/adapter/entry.S)")
  , ("rb_heap_halt_record", "RBHP magic, break, increment (replacement/saclac/src/heap_break.rs)")
  , ("XM1_SACLAC_SELECTION_HALT", "halted flag and unknown sender (replacement/saclac/root/src/selection_halt.rs)")
  , ("rb_render_frame_record", "RBFR frame record, layout 1 (replacement/render_adapter/README.md)") ]

-- | Terminal words and the bank's panic record the plan reads when the image defines them
-- (agent/HaltPark), ahead of the halt records.
optionalHaltSymbols :: [(String, String)]
optionalHaltSymbols =
  [ ("rb_unit_terminal", "one byte lane per core (byte 0 core 0, byte 1 core 1), nonzero once that core entered the unit halt or panic path (HaltPark)")
  , ("rb_unit_terminal_mark", "per core the running task record pointer of the last task that entered the terminal path, never cleared; 0 = none (HaltPark)")
  , ("rb_unit_panic_record", "RBPN magic, the first panic's location, line, column, return into rb_unit_panic, later count (replacement/menu_engine/adapter/entry.S)") ]

-- | The windows that say whether the unit halted or panicked; every resume plan reads them.
terminalSymbols :: [String]
terminalSymbols = ["rb_unit_terminal", "rb_unit_terminal_mark", "rb_unit_panic_record", "rb_unit_halt_record"]

data Region = Region Role Word32 Int String

regions :: PlanScope -> [F.Symbol] -> Either String [Region]
regions scope symbols = do
  trace <- F.lookupSymbol symbols "XM1_TRACE"
  unless (F.symbolSize trace == fromIntegral traceBytes)
    (Left ("XM1_TRACE is " ++ show (F.symbolSize trace) ++ " bytes, not schema 1's " ++ show traceBytes))
  body <- F.symbolAddress <$> F.lookupSymbol symbols "__fixed_body_start"
  halts <- forM haltSymbols $ \(name, evidence) -> do
    symbol <- F.lookupSymbol symbols name
    when (F.symbolSize symbol == 0) (Left (name ++ " has no size"))
    pure (Region (HaltRecord name) (F.symbolAddress symbol) (fromIntegral (F.symbolSize symbol)) (name ++ ": " ++ evidence))
  let terminal = [ Region (HaltRecord name) (F.symbolAddress symbol) (fromIntegral (F.symbolSize symbol)) (name ++ ": " ++ evidence)
                 | (name, evidence) <- optionalHaltSymbols, Right symbol <- [F.lookupSymbol symbols name], F.symbolSize symbol > 0 ]
  let alias = uncachedAlias (F.symbolAddress trace)
      at offset = alias + fromIntegral offset
      perCore role offset bytes what = [Region (role core) (at (offset core)) bytes ("XM1_TRACE core " ++ show core ++ " " ++ what ++ viaAlias) | core <- [0 .. coreCount - 1]]
      viaAlias = " through the bit-30 uncached alias (E-XM1-MPU-BOOT-RECORD-150; replacement/trace/src/lib.rs)"
      -- Stock's live-view pool and pipeline words, read twice: with the status, and again after the
      -- rings through the bit-30 uncached alias, which also keeps the two reads' capture files apart
      -- (read-ram names them by address).
      liveView sample which = [ Region (LiveView sample (liveName w)) (if sample == 0 then liveAddress w else uncachedAlias (liveAddress w)) (liveBytes w) (livePurpose w ++ which)
                              | w <- liveViewWindows ]
      -- Root's cycle count next to each live-view read: task 43's stack-mark scans, which core 0's
      -- driver raises once per Root cyclic wake (replacement/saclac/src/stock.rs). The second read
      -- starts at the mark's used word, so read-ram's file for it differs from the first's.
      task43Scans = marksOffset + 2 * markStride + 4
      rootCycles sample = [ Region (RootCycles sample) (at (task43Scans - 4 * sample)) (4 + 4 * sample)
                            ("XM1_TRACE task 43's stack-mark " ++ (if sample == 0 then "scans" else "used and scans") ++ ": Root's cycle count (one per cyclic wake 0x4b), "
                               ++ (if sample == 0 then "first" else "second") ++ " live-view read" ++ viaAlias) ]
      -- Each core's display-interrupt count (owned counter 5 of its counter table, raised by the
      -- owned scanout commit entries) next to each live-view read; the second read starts a word
      -- earlier, so read-ram's file for it differs from the first's.
      scanoutCommits sample = [ Region (ScanoutCommits sample core) (at (counterOffset core + 4 * scanoutCommitCounter - 4 * sample)) (4 + 4 * sample)
                                ("XM1_TRACE core " ++ show core ++ " counter " ++ show scanoutCommitCounter ++ ": display interrupts through xm1_scanout_commit_zero/_one, "
                                   ++ (if sample == 0 then "first" else "second") ++ " live-view read" ++ viaAlias)
                              | core <- [0 .. coreCount - 1] ]
  pure $
    [ Region Flag flagAddress 4 "0x61c008 preloaded flag: 1 = SD RAM image running, 0 = NAND boot; read by 0x657184 (bytes, reports/replacement-inventory-baseline.md), set by recovery/SdRamImage.hs"
    , Region TraceHead alias headBytes ("XM1_TRACE header, per-core status and panic records, schema 1" ++ viaAlias)
    , Region Refusals (at refusalCountsOffset) refusalRegionBytes ("XM1_TRACE refusal area: claimed and dropped counts, then per core 48 slots of each refusal site's first 4 records" ++ viaAlias)
    , Region Exceptions (at exceptionOffset) (coreCount * exceptionStride + 4 * markStride) ("XM1_TRACE per-core CPU exception records and the stack marks (handler stacks, task 43, menu engine)" ++ viaAlias)
    , Region Task1StackLow task1StackLowAddress task1StackLowBytes "task 1's stack [0xa4b200, 0xa4be00), its low 1,024 B kept for stock callees, patterned 0x01: tripwire, read at every stop (HandlerStack, task record)" ]
    ++ terminal ++ halts
    ++ [Region (Lens name) address bytes purpose | (name, address, bytes, purpose) <- lensWindows]
    ++ [Region (LensCom name) address bytes purpose | (name, address, bytes, purpose) <- lensComWindows]
    ++ rootCycles 0 ++ scanoutCommits 0 ++ liveView 0 " (first read)"
    ++ [ Region BankRecord (body - 32) 32 "fixed record header at __fixed_body_start - 32: magic, load address, size, CRC, build id, BSS bounds (replacement/fixed_image/Replacement/FixedImage/Record.hs)" ]
    ++ [Region HeapBreak heapBreakAddress 4 "general heap break word of runtime_extend_heap_break 0x72b110 (replacement/saclac/src/heap_break.rs; emulation/README.md heap log)"]
    ++ [Region (AutoPowerOff name) address 4 purpose | (name, address, purpose) <- autoPowerOffCells]
    ++ perCore Counters counterOffset (counterCapacity * 4) "counter table: direct-call stubs 0..191, bank service bodies 192..383, owned 384..511"
    ++ [Region Census (at censusOffset) (coreCount * censusWords * 4) ("XM1_TRACE dispatch census, core 0 then core 1, 7104 bits each: saclac and modal table entries owned dispatchers entered" ++ viaAlias)]
    ++ perCore KeepFirst keepOffset (keepCapacity * recordBytes) "keep-first ring"
    ++ perCore Wrapping wrapOffset (wrapCapacity * recordBytes) "wrapping ring"
    ++ [ Region StatusAgain (at statusOffset) (coreCount * statusStride) ("XM1_TRACE per-core status again, after the rings, to bound wrapping writes made during the read" ++ viaAlias) ]
    ++ rootCycles 1 ++ scanoutCommits 1 ++ liveView 1 " (second read, uncached alias)"
    ++ [ Region BootLogControl bootLogControlAddress 12 "stock boot record 1 logger cells: buffer, first and second index (setter 0x4090, logger 0x40b0, buffer set at 0x1e6c; boot-40048 bytes)"
       , Region BootLog bootLogAddress bootLogBytes "boot log 0x400a0040: on the SD route stock boot record 1 (patched) logs counter 0xfff91000 and code pairs here (boot-40048 0x40b0; calls 0x1d40..0x1fbc unpatched); other routes' writers not established" ]
    ++ [ Region DispatchTables dispatchTablesAddress dispatchTablesBytes "saclac table bases 0xf133ec/0xf12074 and the 37 action and 37 second tables (replacement/saclac/src/stock.rs; image 5 bytes), checked against the booted image"
       | scope == PlanFull ]
    ++ [ Region ModalTables address bytes "modal action pointers 0xcfe2a8 and the 174 controllers' action tables (rb_modal_dispatch; image 5 bytes), checked against the booted image"
       | scope == PlanFull, (address, bytes) <- modalRuns ]
    ++ [ Region LogHeader logStoreAddress logStoreHeaderBytes "syslog Ver 2.3 store header: capacity +0x1c, next index +0x1e (reports/console-trace-instrument.md, E-LOG-STORE-150)"
       , Region Tick tickAddress 4 "loader tick cell 0x400c0800, the log store's tick (reports/firmware-extraction.md, E-LOG-TICK-SOURCE-150)"
       , Region StrobeState strobeStateAddress 4 "stock's strobe charger state 0x96b56c (dispatcher 0x6b21e0, x70view c44204c8c1): 8 = its last trickle poll read the charge done, 9/10 = trickling, not done" ]
    ++ [ Region LogSlots (logStoreAddress + fromIntegral logStoreHeaderBytes) (logStoreBytes - logStoreHeaderBytes) "syslog store slots, 8188 x 16 B to 0x400c07f4 (reports/console-trace-instrument.md, E-LOG-STORE-150)"
       | scope == PlanFull ]

-- | The plan's windows, at most 248 bytes each; refuses a plan over 2,032 requests.
planWindows :: PlanScope -> [F.Symbol] -> Either String [Window]
planWindows scope symbols = do
  parts <- regions scope symbols
  let chunks = concat [ [ (role, address + fromIntegral offset, min maxWindowBytes (bytes - offset), purpose ++ suffix n count)
                        | (n, offset) <- zip [1 :: Int ..] offsets ]
                      | Region role address bytes purpose <- parts
                      , let offsets = [0, maxWindowBytes .. bytes - 1]
                            count = length offsets ]
      suffix n count = if count == 1 then "" else " [" ++ show n ++ "/" ++ show count ++ "]"
      windows = [Window index address bytes purpose role | (index, (role, address, bytes, purpose)) <- zip [0 ..] chunks]
  unless (length windows <= maxRequests)
    (Left ("plan has " ++ show (length windows) ++ " windows, over read-ram's " ++ show maxRequests ++ " requests"))
  unless (all (\w -> windowBytes w >= 1 && windowBytes w <= maxWindowBytes && length (windowPurpose w) <= 256) windows)
    (Left "a window leaves read-ram's 1..248 bytes or its purpose exceeds 256 characters")
  pure windows

hex8 :: Word32 -> String
hex8 value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

-- | The plan to read after an attach that ended before window `from`: the windows from `from` on,
-- preceded by the trace header group, the refusal area, the exception records, task 1's stack low
-- end, the heap break, stock's strobe state, the auto power-off override's cells, the terminal
-- words with the unit halt and panic records, both samples of stock's live-view pool and words with
-- Root's cycle count, the first keep-first window of each core (the initialisation records) and the
-- boot log, which bracket this capture's rings, tie it to the earlier boot and give every stop its
-- tripwire, heap, charge label, override, halt/panic and live view reads. Windows keep their
-- indices in the full plan; `renderPlan` numbers them by position.
resumePlan :: Int -> [Window] -> Either String [Window]
resumePlan from full = do
  unless (from >= 0 && from < length full) (Left ("resume window " ++ show from ++ " is outside the plan's 0.." ++ show (length full - 1)))
  let firstOf role = take 1 [windowIndex w | w <- full, windowRole w == role]
      identity = [ windowIndex w | w <- full
                 , windowRole w `elem` [TraceHead, Refusals, Exceptions, Task1StackLow, HeapBreak, StrobeState] || isAutoPowerOff (windowRole w) || isTerminal (windowRole w) || isLiveRead (windowRole w) || isLensCom (windowRole w) ]
        ++ firstOf BootLog ++ concat [firstOf (KeepFirst core) | core <- [0 .. coreCount - 1]]
  pure [w | w <- full, windowIndex w >= from || windowIndex w `elem` identity]
  where
    isAutoPowerOff role = case role of AutoPowerOff _ -> True; _ -> False
    isTerminal role = case role of HaltRecord name -> name `elem` terminalSymbols; _ -> False
    isLiveRead role = case role of LiveView _ _ -> True; RootCycles _ -> True; ScanoutCommits _ _ -> True; _ -> False
    isLensCom role = case role of LensCom _ -> True; _ -> False

renderPlan :: [Window] -> B.ByteString
renderPlan windows = renderRows [(windowAddress w, windowBytes w, windowPurpose w) | w <- windows]

-- | A plan document from (address, length, purpose) rows, indexed by position.
renderRows :: [(Word32, Int, String)] -> B.ByteString
renderRows rows = L.toStrict (encode (object ["windows" .= zipWith window [0 :: Int ..] rows])) <> "\n"
  where window index (address, bytes, purpose) = object ["index" .= index, "address" .= hex8 address, "length" .= bytes, "purpose" .= purpose]

-- | A plan document's windows as index, address, length and purpose.
parsePlan :: B.ByteString -> Either String [(Int, Word32, Int, String)]
parsePlan bytes = do
  value <- eitherDecodeStrict' bytes :: Either String Value
  rows <- parseEither (withObject "plan" (.: "windows")) value
  forM rows $ \row -> do
    (index, address, size, purpose) <- parseEither (withObject "window" $ \o -> (,,,) <$> o .: "index" <*> o .: "address" <*> o .: "length" <*> o .: "purpose") row
    case address of
      '0' : 'x' : digits | length digits == 8, all isHexDigit digits, [(a, "")] <- readHex digits -> Right (index, a, size, purpose)
      _ -> Left ("plan window address is not 0xXXXXXXXX: " ++ address)
