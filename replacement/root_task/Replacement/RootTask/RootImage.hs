-- | The words that put the separate Root image (`replacement/saclac/root_image`) in an owned FFBOOT.
module Replacement.RootTask.RootImage
  ( Step (..)
  , ExitForm (..)
  , Control (..)
  , controlWords
  , testStart
  , imageStart
  , parentDigest
  , linkDigest
  , rootOneLinkDigest
  , exitStub
  , core1Stub
  , core1Leaving
  , usbWindows
  , rootChanges
  , SoakPace (..)
  , soakStart
  , rootUpdate
  , shotChanges
  , Shot (..)
  , shotOf
  , ShotTable (..)
  , shotTable
  , refusedBytes
  , twinDifferences
  ) where

import Control.Monad (forM, unless)
import Data.Bits (complement, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (sortOn, zip4)
import Data.Word (Word16, Word32, Word8)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)
import Replacement.RootTask.WitnessPlacement (checkWitnessPatches, trapFill)

-- | `Soak` runs the Thumb soak beside stock's Task 43; `Owned` also enters the owned Task 43 and keeps the soak;
-- `OwnedAlone` is `Owned` without Task 42's creation.
data Step = Soak | Owned | OwnedAlone deriving (Eq, Show)

-- | `StockExit` is the control: the interrupt exit keeps the last resumed task's IT bits.
data ExitForm = RestoringExit | StockExit deriving (Eq, Show)

-- | What a control image does in Task 42, whose burst becomes the call, or on the first return into an IT block.
data Control
  = TaskPanic -- ^ Task 42 panics after 600 bursts, when the boot's lamp stream has ended.
  | MaskedPanic -- ^ Task 42 panics with IRQ masked.
  | HandlerPanic -- ^ The interrupt exit panics.
  | RootPanic -- ^ Task 43 panics at its first message after 400 bursts, in live view, in place of the stack check.
  | GuardDamage -- ^ Task 42 clears the lowest word of Task 43's stack before each burst.
  | ThumbAbort -- ^ Task 42 loads from stock's no-access window at 0x1450000 in Thumb state.
  | ThumbService -- ^ Task 42 makes an svc in Thumb state.
  deriving (Eq, Show)

-- | The control's words, below `core1Stub`, and the call of `xm1_root_soak_burst` it replaces, in the image. The panic
-- enters core's `panic_bounds_check` with a location of its own, line 777.
controlWords :: Control -> (String -> Either String Word32) -> (Word32 -> Word32) -> Either String ([(Word32, Word32)], [Change])
controlWords control symbol imageWord = do
  panics <- symbol "_RNvNtCsjw6Ar5Xz5I4_4core9panicking18panic_bounds_check"
  site <- symbol "xm1_root_soak_call"
  burst <- symbol "xm1_root_soak_burst"
  let code = case control of
        TaskPanic -> -- ldr r12, [pc, #12]; ldr r12, [r12]; cmp r12, #600; ldrlo pc, [pc, #4]; b past the two words
          [0xe59fc00c, 0xe59cc000, 0xe35c0f96, 0x359ff004, 0xea000001, burstCount, burst .|. 1] ++ panicking panics
        MaskedPanic -> 0xf10c0080 : panicking panics -- cpsid i
        HandlerPanic -> panicking panics
        RootPanic -> -- ldr r12, [pc, #12]; ldr r12, [r12]; cmp r12, #400; bxlo lr; b past the word
          [0xe59fc00c, 0xe59cc000, 0xe35c0f64, 0x312fff1e, 0xea000000, burstCount] ++ panicking panics
        GuardDamage -> -- ldr r12, [pc, #4]; str r12, [r12]; ldr pc, [pc]
          [0xe59fc004, 0xe58cc000, 0xe59ff000, taskStack, burst .|. 1]
        ThumbAbort -> [0xe3a00000, 0xe3400145] ++ inThumb 0xbf006800 -- mov r0, #0; movt r0, #0x145; ldr r0, [r0]; nop
        ThumbService -> inThumb 0xbf00df4e -- svc #0x4e; nop
      start = core1Stub - 4 * fromIntegral (length code)
      stays = 0xfa000000 .|. ((burst - site - 8) `shiftR` 2 .&. 0xffffff)
      fill = [(at, if word == here then at else word) | (at, word) <- zip [start, start + 4 ..] code]
  unless (imageWord site == stays) (Left "the soak does not call its burst where the control replaces it")
  entry <- (.|. 0x01000000) <$> jump site start
  handler <- jump (exitStub + 20) start
  check <- (.&. complement 1) <$> symbol "xm1_saclac_check_stack_guard"
  unless (check .&. 3 == 0) (Left "the stack check is not at a word")
  pure (fill, case control of
    HandlerPanic -> [Change (exitStub + 20) 0 handler]
    RootPanic -> [Change check (imageWord check) 0xf000f8df, Change (check + 4) (imageWord (check + 4)) start] -- ldr.w pc, [pc]
    _ -> [Change site stays entry])
  where
    here = 0xffffffff -- the location's own address, a file name of no bytes
    burstCount = 0xbf19cc
    panicking target =
      [ 0xe3a00005, 0xe3a01003, 0xe28f2008, 0xe59fc000, 0xe12fff3c -- mov r0, #5; mov r1, #3; add r2, pc, #8; ldr r12, [pc]; blx r12
      , target .|. 1, here, 0, 777, 1 ]
    inThumb word = [0xe28fc001, 0xe12fff1c, word, 0xe7fee7fe] -- add r12, pc, #1; bx r12; the case; b .

-- | Runs the fault path (`xm1_off_test`) from Task 43's first message at tick 5120 or later, 10 ms each, in place of the
-- stack check. The words go below `core1Stub`, in an image that holds the link.
testStart :: (B.ByteString, String -> Either String Word32) -> B.ByteString -> Either String [Change]
testStart (link, symbol) boot = do
  check <- (.&. complement 1) <$> symbol "xm1_saclac_check_stack_guard"
  let at = fromIntegral (check - imageStart)
      code = [0xe59fc00c, 0xe59cc000, 0xe35c0b05, 0x312fff1e, 0xe59ff000, 0x400c0800, 0xb2860c]
        -- ldr r12, [pc, #12]; ldr r12, [r12]; cmp r12, #5120; bxlo lr; ldr pc, [pc]
      start = core1Stub - 4 * fromIntegral (length code)
      spans = zip [start, start + 4 ..] code
  unless (check .&. 3 == 0 && check > imageStart && at + 8 <= B.length link) (Left "the stack check is not at a word of the link")
  unless (B.take 8 (B.drop at link) == B.take 8 (B.drop (fromIntegral check) boot)) (Left "the image does not hold the link's stack check")
  unless (all ((== trapFill) . wordAt boot . fst) spans) (Left "the words below core 1's stub are taken")
  pure ([Change address trapFill word | (address, word) <- spans]
    ++ [Change check (wordAt boot check) 0xf000f8df, Change (check + 4) (wordAt boot (check + 4)) start]) -- ldr.w pc, [pc]

imageStart :: Word32
imageStart = 0xb3e000

-- | The admitted parent FFBOOT, `root-image-fits-link.bin`, and that file in ROOT1.
parentDigest, linkDigest, rootOneLinkDigest :: String
parentDigest = "48bd84988bb1d1bc5dcc73fd9353c9090c95b01978f853c624fea85cb49cf0d4"
linkDigest = "68573e0fa26659a36ed04dfe2fe164ba1bb34df2da165f34d3ecd9324fb8a138"
rootOneLinkDigest = "9aa55851e234bf0e7a80eebd6bc37ee4898d1cf22730a7fdd0821e77b76f4a5c"

-- | In the retired run "blocks", at its end; the held loops fill it from `0x4b518` up.
exitStub, core1Stub :: Word32
exitStub = 0x4bd34
core1Stub = exitStub - 4 * fromIntegral (length core1Words)

-- | Core 1's tick callback leaves through this. A tick that interrupted Thumb code writes class `thumbOnCore1`, the
-- interrupted pc with bit 0 set and the status to domain B's exception record, and counts in its frame word 0. A record of
-- another class stays. The frame is `{status, r0-r3, r12, lr, pc}`: an outermost tick's at the address the interrupt entry
-- pushed at `0x70001ffc`, a nested tick's above the callback's own two words.
core1Words :: [Word32]
core1Words =
  [ 0xe3010ff4 -- movw r0, #0x1ff4
  , 0xe3470000 -- movt r0, #0x7000
  , 0xe15d0000 -- cmp sp, r0
  , 0x05900008 -- ldreq r0, [r0, #8]
  , 0x128d0008 -- addne r0, sp, #8
  , 0xe5901000 -- ldr r1, [r0]
  , 0xe3110020 -- tst r1, #0x20
  , 0x0a00000f -- beq done
  , 0xe30f20d8 -- movw r2, #0xf0d8
  , 0xe344200d -- movt r2, #0x400d
  , 0xe5923000 -- ldr r3, [r2]
  , 0xe3530000 -- cmp r3, #0
  , 0x13530000 .|. thumbOnCore1 -- cmpne r3, #thumbOnCore1
  , 0x1a000009 -- bne done
  , 0xe5821038 -- str r1, [r2, #0x38]
  , 0xe590101c -- ldr r1, [r0, #0x1c]
  , 0xe3811001 -- orr r1, r1, #1
  , 0xe5821040 -- str r1, [r2, #0x40]
  , 0xe5921004 -- ldr r1, [r2, #4]
  , 0xe2811001 -- add r1, r1, #1
  , 0xe5821004 -- str r1, [r2, #4]
  , 0xf57ff05f -- dmb sy
  , 0xe3a01000 .|. thumbOnCore1 -- mov r1, #thumbOnCore1
  , 0xe5821000 -- str r1, [r2]
  , 0 ] -- done: b to the word the hook replaced

-- | The words at `core1Stub` that go on to @passed@.
core1Leaving :: Word32 -> Either String [Word32]
core1Leaving passed = (\leave' -> init core1Words ++ [leave']) <$> jump (exitStub - 4) passed

-- | The class of the vector at 0x14, which ARMv7-R does not take.
thumbOnCore1 :: Word32
thumbOnCore1 = 5

-- | `AsLinked` bursts take 2.9 ms from a tick on, so few interrupts return straight into one. `PastATick` bursts take 11.7
-- ms and are ten times as far apart.
data SoakPace = AsLinked | PastATick deriving (Eq, Show)

-- | Starts Task 42 in an image that `OwnedAlone` staged. @flat@ is the link's image; its soak must be in @boot@.
soakStart :: SoakPace -> (String -> Either String (Word32, Word32)) -> B.ByteString -> B.ByteString -> Either String [Change]
soakStart pace symbol flat boot = do
  _ <- forM ["xm1_root_start_soak", "xm1_root_soak", "xm1_root_soak_burst", "xm1_root_soak_descriptor"] $ \name -> do
    (at, bytes) <- symbol name
    let from = at .&. complement 1
        run base = B.take (fromIntegral bytes) . B.drop (fromIntegral (from - base))
    unless (bytes /= 0 && run imageStart flat == run 0 boot) (Left (name ++ " is not in the image as linked"))
  (start, _) <- symbol "xm1_root_start_soak"
  word <- (.|. 0x01000000) <$> jump soakCall start
  unless (wordAt boot soakCall == soakCallBefore) (Left "the constructor's call after Task 43's creation is not the parent's")
  (task, length') <- symbol "xm1_root_soak"
  paced <- case pace of
    AsLinked -> Right []
    PastATick -> forM soakPaces $ \(before, after) -> case [at | at <- [task, task + 4 .. task + length' - 4], wordAt boot at == before] of
      [at] -> Right (Change at before after)
      _ -> Left ("the soak does not hold 0x" ++ showHex before " once")
  pure (Change soakCall soakCallBefore word : paced)

-- | mov r0, #21504 (the pairs of a burst) and movne r0, #10, moveq r0, #20 (its sleeps in ms), and their longer forms.
soakPaces :: [(Word32, Word32)]
soakPaces = [(0xe3a00b15, 0xe3a00a15), (0x13a0000a, 0x13a00064), (0x03a00014, 0x03a000c8)]

-- | The owned constructor's call after Task 43's creation, and its word without the soak.
soakCall, soakCallBefore :: Word32
soakCall = 0xef8d48
soakCallBefore = 0xeb03c5ae

-- | Tasks 42 and 43 and each task a callback of Root runs on (`root1-callbacks.tsv`). Task 45, on core 1, keeps its stock
-- callback.
core0Tasks :: [Word32]
core0Tasks = [28, 42, 43, 44, 47, 48, 50, 55, 99]

-- | Task ids of `core0Tasks` whose word in stock's class table, 1 for core 0 and 2 for core 1, is not 1.
misplacedTasks :: B.ByteString -> [Word32]
misplacedTasks boot = [task | task <- core0Tasks, wordAt boot (0x7cad9c + 4 * (task - 1)) /= 1]

-- | Task 43's stack, 32 KiB that end at the image. The bank's body holds zeros there; task creation paints it.
taskStack :: Word32
taskStack = imageStart - 0x8000

-- | What the USB read adds: the last message Task 43 staged, the image's CRC with its record, and core 1's exception
-- record.
usbWindows :: [(String, Word32, Word32)]
usbWindows = [("task43_message", 0x4169d374, 12), ("root_record", 0xbf19bc, 0x44), ("shot_refusal_holds_and_position_inputs", 0xbf19ac, 16), ("core1_exception", 0x400df0d8, 0x44)]

-- | Whose shot the link's Root sends (`XM1_ROOT_SHOT_SOURCE` in `saclac/root_image/switch_off.rs`).
data Shot = NoShot | CameraShot | EmulatorShot deriving (Eq, Show)

-- | Refused: a Root that takes a shot and lets the image unit start over a running motor. The hold's code is what names
-- its counter.
shotOf :: (B.ByteString, String -> Either String Word32) -> Either String Shot
shotOf (link, symbol) = do
  at <- symbol "XM1_ROOT_SHOT_SOURCE"
  shot <- case B.unpack (B.take 16 (B.drop (fromIntegral (at - imageStart)) link)) of
    bytes | bytes == word "XM1:shot=none   " -> Right NoShot
          | bytes == word "XM1:shot=camera " -> Right CameraShot
          | bytes == word "XM1:shot=emulate" -> Right EmulatorShot
    _ -> Left "the link does not say whose shot it takes"
  holds <- symbol "XM1_ROOT_LIVE_VIEW_HOLDS"
  unless (shot == NoShot || any ((== holds) . wordAt link) [0, 4 .. fromIntegral (B.length link) - 4])
    (Left "the link takes a shot without the hold of live view's start")
  pure shot
  where word = map (fromIntegral . fromEnum)

-- | The word changes that put a later link in the place of the one an image holds. A link is its bytes from `imageStart`
-- and its symbols.
rootUpdate :: (B.ByteString, String -> Either String Word32) -> (B.ByteString, String -> Either String Word32) -> B.ByteString -> Either String [Change]
rootUpdate (old, oldSymbol) (new, newSymbol) boot = do
  oldBytes <- linked "old" old oldSymbol
  newBytes <- linked "new" new newSymbol
  let bank = B.take (0xbf1a00 - fromIntegral imageStart) (B.drop (fromIntegral imageStart) boot)
      held = oldBytes <> B.replicate (B.length bank - B.length oldBytes) 0
      next = newBytes <> B.replicate (B.length bank - B.length newBytes) 0
  unless (bank == held) (Left "the bank does not hold the old link")
  sites <- forM published $ \(at, link, name, needed) -> do
    was <- (.|. link) <$> (oldSymbol name >>= jump at)
    now <- (.|. link) <$> (newSymbol name >>= jump at)
    let word = wordAt boot at
    if word == was then pure [Change at word now]
      else if needed then Left ("0x" ++ showHex at " does not enter the old link") else pure []
  pure ([Change (imageStart + fromIntegral at) (wordAt held (fromIntegral at)) (wordAt next (fromIntegral at))
      | at <- [0, 4 .. B.length bank - 4], B.take 4 (B.drop at held) /= B.take 4 (B.drop at next)]
    ++ filter (\change -> changeOld change /= changeNew change) (concat sites))
  where
    linked which bytes symbol = do
      size <- subtract imageStart <$> symbol "__root_end"
      unless (size .&. 3 == 0 && fromIntegral size <= B.length bytes && size <= 0xbf19ac - imageStart) (Left ("the " ++ which ++ " link does not fit"))
      pure (B.take (fromIntegral size) bytes)
    -- Site, link bit, symbol, and whether every step publishes it.
    published =
      [ (0xef8d1c, 0x01000000, "xm1_root_create_task_bridge", True), (0xef8d48, 0x01000000, "xm1_root_start_soak", False)
      , (0x437a4, 0, "xm1_root_count_resume", True), (exitStub + 20, 0, "xm1_root_count_return", True)
      , (0xf01bc8, 0, "xm1_saclac_driver_bridge", True), (0xefcb88, 0, "xm1_saclac_router_entry_bridge", True)
      , (0xefca6c, 0, "xm1_saclac_dispatch_entry_bridge", True) ]

-- | Words of stock that change in an image whose Root can take a shot. `0xefbf58` sends 0x3f49 without Root's gate; only the
-- USB service writes 0x84 and 0xa6 at configuration index 0x80 reach it (`0xdc7564`, `0xdc19a4`). Core 0's start code gives
-- abort mode's stack `[0x70000a00,0x70000b00)` and its other half to the interrupt stack above: a photo without a lens nests
-- up to 5,152 bytes, 36 more than stock's stack holds, and a fault takes 152.
shotChanges :: Shot -> B.ByteString -> Either String [Change]
shotChanges NoShot _ = pure []
shotChanges _ boot = concat <$> forM [(0xefbf58, 0xe92d4ff0, trapFill), (0x1964, 0xe2477c02, 0xe2477c03), (0x1978, 0xe2477c02, 0xe2477c01)] change
  where
    change (at, old, new)
      | wordAt boot at == new = pure []
      | wordAt boot at == old = pure [Change at old new]
      | otherwise = Left ("0x" ++ showHex at " holds neither stock's word nor the shot's")

-- | The retired spans the step occupies and its word changes, with the linked image's symbols. `0xef8d1c` and `0xef8d48`
-- are in the parent's owned Task 43 constructor. Refused: a site that does not hold the word replaced, and whatever
-- `checkWitnessPatches` refuses.
rootChanges :: Step -> ExitForm -> (String -> Either String Word32) -> B.ByteString -> Either String ([(Word32, Word32)], [Change])
rootChanges step form symbol boot = do
  createTask <- call 0xef8d1c "xm1_root_create_task_bridge"
  soak <- case step of
    OwnedAlone -> pure []
    _ -> (\word -> [Change soakCall soakCallBefore word]) <$> call soakCall "xm1_root_start_soak"
  resume <- to 0x437a4 "xm1_root_count_resume"
  entries <- case step of
    Soak -> pure []
    _ -> sequence
      [ to 0xf01bc8 "xm1_saclac_driver_bridge" >>= \word -> pure (Change 0xf01bc8 0xe92d48f0 word)
      , to 0xefcb88 "xm1_saclac_router_entry_bridge" >>= \word -> pure (Change 0xefcb88 0xe92d4800 word)
      , to 0xefca6c "xm1_saclac_dispatch_entry_bridge" >>= \word -> pure (Change 0xefca6c 0xe92d4ff0 word) ]
  counted <- to (exitStub + 20) "xm1_root_count_return"
  back <- jump (exitStub + 16) 0x40364
  enter <- jump 0x40360 exitStub
  hook <- jump 0xd0b58 core1Stub
  passed <- branchTarget 0xd0b58 (wordAt boot 0xd0b58)
  core1Code <- core1Leaving passed
  unless (null (misplacedTasks boot)) (Left ("tasks " ++ show (misplacedTasks boot) ++ " do not run on core 0"))
  let -- bic r1, r1, #0x100 (A); msr SPSR_fsxc, r1; tst r1, #0xfc00; tsteq r1, #0x6000000 (IT); beq 0x40364; b count
      code = [0xe3c11c01, 0xe16ff001, 0xe3110b3f, 0x03110406, (back .&. 0x0fffffff), counted]
      stub = [Change at trapFill word | (at, word) <- zip [exitStub, exitStub + 4 ..] code]
      exit = case form of
        RestoringExit -> Change 0x40360 0xe169f001 enter : stub
        StockExit -> []
      sites = [Change 0xef8d1c 0xebe0b42d createTask, Change 0x437a4 0xe8bd0ff0 resume] ++ soak ++ entries
      watch = Change 0xd0b58 (wordAt boot 0xd0b58) hook : [Change at trapFill word | (at, word) <- zip [core1Stub, core1Stub + 4 ..] core1Code]
      changes = sortOn changeAddress (exit ++ watch ++ sites)
  _ <- forM changes $ \change ->
    unless (wordAt boot (changeAddress change) == changeOld change)
      (Left ("0x" ++ showHex (changeAddress change) " does not hold the word the step replaces"))
  occupied <- case form of
    RestoringExit -> checkWitnessPatches boot [(core1Stub, bytes (core1Code ++ code))]
    StockExit -> checkWitnessPatches boot [(core1Stub, bytes core1Code)]
  pure (occupied, changes)
  where
    to at name = symbol name >>= jump at
    call at name = (.|. 0x01000000) <$> to at name
    -- The callback ends in a branch to the witness's step gate.
    branchTarget at word
      | word .&. 0xff000000 == 0xea000000 = Right (at + 8 + 4 * (word .&. 0xffffff) - (if testBit word 23 then 0x4000000 else 0))
      | otherwise = Left ("0x" ++ showHex at " is not a branch")
    bytes = B.concat . map (\word -> B.pack [fromIntegral (word `shiftR` place) | place <- [0, 8, 16, 24]])

-- | `ShotLimits` of `replacement/saclac/peers/src/shot.rs` in the link.
data ShotTable = ShotTable
  { tableRequest, tableVaries :: [Word8]
  , tableCallbacks :: [Word8]
  , tableFollowing :: [Word16]
  , tableTicks, tableMovement, tableDrive, tableExposure, tableFrame :: Word32
  } deriving (Eq, Show)

tableBytes :: Word32
tableBytes = 348

shotTable :: (B.ByteString, String -> Either String Word32) -> Either String ShotTable
shotTable (link, symbol) = do
  at <- subtract imageStart <$> symbol "XM1_ROOT_SHOT_TABLE"
  let table = B.take (fromIntegral tableBytes) (B.drop (fromIntegral at) link)
      bytes from count = B.unpack (B.take count (B.drop from table))
  unless (B.length table == fromIntegral tableBytes) (Left "the shot table is not in the link")
  pure ShotTable
    { tableRequest = bytes 0 152, tableVaries = bytes 152 152, tableCallbacks = bytes 304 6
    , tableFollowing = takeWhile (/= 0) [fromIntegral (wordAt table (312 + (n .&. complement 1) * 2) `shiftR` (16 * fromIntegral (n .&. 1))) | n <- [0 .. 7]]
    , tableTicks = wordAt table 328, tableMovement = wordAt table 332, tableDrive = wordAt table 336
    , tableExposure = wordAt table 340, tableFrame = wordAt table 344 }

-- | The bytes of the second table's request that a Root with the first one refuses. It names the first of them.
refusedBytes :: ShotTable -> ShotTable -> [Int]
refusedBytes held sent =
  [at | (at, mine, theirs, varies) <- zip4 [0 ..] (tableRequest held) (tableRequest sent) (tableVaries held), mine /= theirs, varies == 0]

-- | Where an image for the camera and its twin with the emulator's shot differ, or what else differs. The first argument is
-- the address of the images' record.
twinDifferences :: Word32 -> (B.ByteString, String -> Either String Word32) -> (B.ByteString, String -> Either String Word32)
  -> B.ByteString -> B.ByteString -> Either String [(String, Word32, Word32)]
twinDifferences imageRecord body twin bodyBoot twinBoot = do
  sources <- (,) <$> shotOf body <*> shotOf twin
  unless (sources == (CameraShot, EmulatorShot)) (Left ("the links take the shots of " ++ show sources))
  unless (B.length bodyBoot == B.length twinBoot) (Left "the images differ in length")
  table <- same "XM1_ROOT_SHOT_TABLE"
  marker <- same "XM1_ROOT_SHOT_SOURCE"
  let allowed = [("shot table", table, tableBytes), ("shot marker", marker, 16), ("body checksum", imageRecord + 12, 4), ("build id", imageRecord + 16, 4)]
      part at = [name | (name, start, size) <- allowed, at >= start && at < start + size]
      differing = [fromIntegral at | (at, a, b) <- zip3 [0 :: Int ..] (B.unpack bodyBoot) (B.unpack twinBoot), a /= b] :: [Word32]
  unless (all (holds bodyBoot body) [(table, tableBytes), (marker, 16)] && all (holds twinBoot twin) [(table, tableBytes), (marker, 16)])
    (Left "an image does not hold its link's table and marker")
  case [at | at <- differing, null (part at)] of
    [] -> pure [(name, minimum found, maximum found + 1) | (name, _, _) <- allowed, let found = [at | at <- differing, name `elem` part at], not (null found)]
    others -> Left (show (length others) ++ " other bytes differ, the first at 0x" ++ showHex (minimum others) "")
  where
    same name = do
      at <- snd body name
      other <- snd twin name
      if at == other then pure at else Left (name ++ " lies at two places")
    holds boot (link, _) (at, size) =
      B.take (fromIntegral size) (B.drop (fromIntegral at) boot) == B.take (fromIntegral size) (B.drop (fromIntegral (at - imageStart)) link)
