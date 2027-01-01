-- | Puts the fault path that switches outputs off (`//replacement/witness:witness-off-runs`) in an image with the K-form
-- witness: its three runs, and core 0's fault and tick calls sent through its entries to their old targets.
module Replacement.RootTask.SwitchOff
  ( Run (..), runName, runStart, runSpace, stateBlocks, switchOffChanges, overIdleParkChanges, Armed (..), armedFaultChanges, armedTerminalChanges
  , FullStack (..), fullStackFaultChanges
  , hasSwitchOff
  ) where

import Control.Monad (forM_, unless)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (sortOn)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)

data Run = Entries | Tails | Body | Core1 | Ticks deriving (Eq, Show, Enum, Bounded)

-- | The section's name in the link.
runName :: Run -> String
runName run = case run of
  Entries -> "entries"
  Tails -> "tails"
  Body -> "body"
  Core1 -> "core1"
  Ticks -> "ticks"

-- | Where `witness-off.ld` links a run, and the bytes it may take there.
runStart, runSpace :: Run -> Word32
runStart run = case run of
  Entries -> 0xb28600
  Tails -> faultTail
  Body -> 0xb27800
  Core1 -> 0xb35800
  Ticks -> 0xb26800
runSpace run = case run of
  Entries -> 0x1f8
  Tails -> 8
  Body -> 0x800
  Core1 -> 0x100
  Ticks -> 0x800

-- | `xm1_trace_wire::switch_off_progress`: its log and its words, start and bytes.
stateBlocks :: [(Word32, Word32)]
stateBlocks = [(0xb20cc0, 0x200), (0xb20fc0, 0x40)]

-- | `xm1_trace_wire::switch_off_progress::IDLE_MARKER`.
idleMarker :: Word32
idleMarker = 0xb20cbc

faultEntry, tickEntry, faultTail, tickTail :: Word32
faultEntry = 0xb28600
tickEntry = 0xb28604
faultTail = 0xb287f8
tickTail = 0xb287fc

-- | Core 0's calls in the K-form bank, each with its condition and the target `fault.rs` and `leaf.rs` give it.
faultCall, tickCall :: Word32
faultCall = 0xb25028
tickCall = 0xb25008

-- | Whether core 0's fault call and its tick enter the path, and its panic entry, body and tick part hold code. The tick enters at the
-- bank's call, or at the exit when core 1 has its own witness.
hasSwitchOff :: B.ByteString -> Bool
hasSwitchOff boot = B.length boot >= 0x1040000
  && fmap (.&. 0xffffff) (jump faultCall faultEntry) == Right (wordAt boot faultCall .&. 0xffffff)
  && (fmap (.&. 0xffffff) (jump tickCall tickEntry) == Right (wordAt boot tickCall .&. 0xffffff) || jump tickExit watchedTick == Right (wordAt boot tickExit))
  && wordAt boot (runStart Entries + 8) `shiftR` 24 == 0xea && wordAt boot (runStart Body) /= 0 && wordAt boot (runStart Ticks) /= 0

-- | Core 1's fault park, core 0's tick exit, and the compares of core 1's leaf and of the shared wait loop.
core1Park, tickExit, leafCompare, waitCompare :: Word32
core1Park = 0xd0cf4
tickExit = 0x40b58
leafCompare = 0xb2ac58
waitCompare = 0xb2a0e0

-- | The `Core1` run's entries (`off_stubs.rs`), and the filler of its range in an image whose core 1 has its own witness.
watchedTick, core1Leaf, core1Wait, filler :: Word32
watchedTick = 0xb35800
core1Leaf = 0xb3580c
core1Wait = 0xb35828
filler = 0xe7f0def0

-- | The spans taken and the changes. With core 1's own witness in the parent the tick is taken before its watch, else at the
-- bank's leaf. Refused: a parent whose runs or state are not clear, whose calls are not the witness's, or whose core 1
-- faults go anywhere but to a park or to that witness.
switchOffChanges :: (Run -> B.ByteString) -> B.ByteString -> Either String ([(Word32, Word32)], [Change])
switchOffChanges linked boot = do
  unless (B.length boot >= 0x1040000) (Left "the image is shorter than its witness")
  toWitness <- jump core1Park 0xb2a00c
  own <- if wordAt boot core1Park == 0xeafffffe then pure False
    else if wordAt boot core1Park == toWitness then pure True
    else Left "core 1's faults go to an unknown place"
  let runs = [Body, Entries, Tails, Ticks] ++ [Core1 | own]
  forM_ runs $ \run -> do
    let bytes = B.length (linked run)
    unless (bytes > 0 && bytes .&. 3 == 0 && bytes <= fromIntegral (runSpace run)) (Left ("the " ++ runName run ++ " run does not fit"))
    holds (if run == Core1 then filler else 0) (runName run) (runStart run) (runSpace run)
  mapM_ (uncurry (holds 0 "state")) stateBlocks
  fault <- target 0xeb faultCall
  toFault <- jump faultCall faultEntry
  fromFault <- jump faultTail fault
  (ticks, fromTick) <- if own then watched else do
    leaf <- target 0x0b tickCall
    toTick <- jump tickCall tickEntry
    from <- jump tickTail leaf
    pure ([Change tickCall (wordAt boot tickCall) (toTick .&. 0xffffff .|. 0x0b000000)], from)
  let code = [ Change at (wordAt boot at) word
             | run <- runs, offset <- [0, 4 .. B.length (linked run) - 4]
             , let at = runStart run + fromIntegral offset
                   word | at == faultTail = fromFault
                        | at == tickTail = fromTick
                        | otherwise = wordAt (linked run) (fromIntegral offset)
             , word /= wordAt boot at ]
  pure ([(runStart run, runStart run + runSpace run) | run <- runs], Change faultCall (wordAt boot faultCall) (toFault .&. 0xffffff .|. 0xeb000000) : ticks ++ code)
  where
    watched = do
      old <- jump tickExit watch
      unless (wordAt boot tickExit == old && wordAt boot leafCompare == 0xe35200c8 && wordAt boot waitCompare == 0xe35c00c8)
        (Left "core 1's witness is not the one these hooks are linked for")
      hooks <- mapM (\(at, to) -> Change at (wordAt boot at) <$> jump at to) [(tickExit, watchedTick), (leafCompare, core1Leaf), (waitCompare, core1Wait)]
      from <- jump tickTail watch
      pure (hooks, from)
    watch = 0xb2a040
    holds word name start size = unless (all ((== word) . wordAt boot) [start, start + 4 .. start + size - 4])
      (Left ("the " ++ name ++ " range at 0x" ++ showHex start " is not clear"))
    target condition at = do
      let word = wordAt boot at
          offset = word .&. 0xffffff
          to = at + 8 + (if offset >= 0x800000 then offset - 0x1000000 else offset) `shiftL` 2
      unless (word `shiftR` 24 == condition && to >= 0xb25000 && to < 0xb26000) (Left ("the word at 0x" ++ showHex at " is not the witness's call"))
      pure to

-- | The same for a parent with the idle stage (`IdlePark.hs`), whose report lists @rows@, each an address with its old and new
-- word. The stage's code moves to `idleMoved` and runs where the path finds nothing armed.
overIdleParkChanges :: (Run -> B.ByteString) -> [(Word32, Word32, Word32)] -> B.ByteString -> Either String ([(Word32, Word32)], [Change])
overIdleParkChanges linked rows parent = do
  unless (B.length parent >= 0x1040000) (Left "the image is shorter than its witness")
  let hooks = [faultCall, spinCompare, waitCompare]
      (code, others) = (filter inBank rows, filter (not . inBank) rows)
      inBank (at, _, _) = any (\(low, high) -> low <= at && at < high) idleBlocks
  unless (sortOn id [at | (at, _, _) <- others] == sortOn id hooks && not (null code) && all (\(_, old, _) -> old == 0) code)
    (Left "the idle stage's report is not one for an image whose core 1 has its own witness")
  forM_ rows $ \(at, _, new) -> unless (wordAt parent at == new) (Left ("the idle stage's word at 0x" ++ showHex at " is changed"))
  let base = restored [(at, old) | (at, old, _) <- rows]
  unless (all ((== 0) . wordAt base) [0xb28600, 0xb28604 .. 0xb287fc]) (Left "the idle stage's bank holds more than its report")
  (occupied, plain) <- switchOffChanges linked base
  unless (all ((== filler) . wordAt parent) (concat [[low + moved, low + moved + 4 .. high + moved - 4] | (low, high) <- idleBlocks])) (Left "the idle stage's new place is taken")
  unless (wordAt parent idleMarker == 0) (Left "the idle marker is not clear")
  unless (wordAt parent idleBank == 0xe30827fc && wordAt parent (idleBank + 4) == 0xe34420b2) (Left "the idle stage's marker is elsewhere")
  words' <- concat <$> mapM (\(low, high) -> mapM relocated [low, low + 4 .. high - 4]) idleBlocks
  unless (length (filter leaves [at | (low, high) <- idleBlocks, at <- [low, low + 4 .. high - 4]]) == 5) (Left "the idle stage's code leaves its bank elsewhere")
  compare' <- case [runStart Core1 + at | at <- [0, 4 .. fromIntegral (B.length (linked Core1)) - 4], wordAt (linked Core1) at == 0xe35c00c8] of
    [at] -> pure at
    _ -> Left "core 1's wait entry has not one last compare"
  toFault <- jump faultTail (idleBank + moved)
  toWait <- jump spinCompare (0xb28690 + moved)
  toOwn <- jump compare' (0xb28780 + moved)
  let new = M.unions
        [ M.fromList ([(faultTail, toFault), (spinCompare, toWait), (compare', toOwn)] ++ words')
        , M.fromList [(changeAddress c, changeNew c) | c <- plain]
        , M.fromList [(at, old) | (at, old, _) <- rows] ]
  pure (occupied ++ [(low + moved, high + moved) | (low, high) <- idleBlocks], [Change at (wordAt parent at) word | (at, word) <- M.toList new, word /= wordAt parent at])
  where
    -- The bounded waits' compare in W2's bank.
    spinCompare = 0xb2806c
    leaves at = word `shiftR` 25 .&. 7 == 5 && not (any (\(low, high) -> low <= to && to < high) idleBlocks)
      where (word, to) = branch at
    branch at = (word, at + 8 + (if offset >= 0x800000 then offset - 0x1000000 else offset) `shiftL` 2)
      where word = wordAt parent at
            offset = word .&. 0xffffff
    relocated at
      | at == idleBank = pure (at + moved, 0xe3002000 .|. (idleMarker .&. 0xf000) `shiftL` 4 .|. idleMarker .&. 0xfff)
      | leaves at = do
          to <- jump (at + moved) (snd (branch at))
          pure (at + moved, fst (branch at) .&. 0xff000000 .|. to .&. 0xffffff)
      | otherwise = pure (at + moved, wordAt parent at)
    restored = B.concat . go 0 . sortOn fst
      where go from [] = [B.drop from parent]
            go from ((at, word) : rest) = B.take (fromIntegral at - from) (B.drop from parent) : bytes word : go (fromIntegral at + 4) rest
            bytes word = B.pack [fromIntegral (word `shiftR` shift) | shift <- [0, 8, 16, 24]]

-- | The idle stage's bank, its distance to the place behind the fault path, and that place.
idleBank, moved, idleMoved :: Word32
idleBank = 0xb28600
moved = 0xd300
idleMoved = idleBank + moved

-- | The bank's code. The outputs' list ends with a zero, for which the report has no row.
idleBlocks :: [(Word32, Word32)]
idleBlocks = [(0xb28600, 0xb286d0), (0xb28780, 0xb287c0)]

-- | What a control arms.
data Armed = Shutter | MotorReset deriving (Eq, Show)

-- | A control over an image with the path: the word is armed and an undefined instruction runs in place of the timeout handler of
-- the shutter's motor A at the start of live view, with the motor still driven.
armedFaultChanges :: Armed -> B.ByteString -> Either String [Change]
armedFaultChanges armed boot = do
  toFault <- jump motorTimeout code
  let words' =
        [ if armed == Shutter then 0xe3001fc0 else 0xe3001fd0, 0xe34410b2 -- r1 = 0x40b20fc0 or 0x40b20fd0, the word
        , 0xe3a0020a -- mov r0, #0xa0000000: armed, due far ahead
        , 0xe5810000 -- str r0, [r1]
        , 0xf57ff04f -- dsb
        , 0xe7f000f0 ] -- udf #0
      placed = zip [code, code + 4 ..] words'
  unless (wordAt boot motorTimeout == 0xe92d4800 && wordAt boot faultCall `shiftR` 24 == 0xeb && wordAt boot faultEntry /= 0) (Left "the image lacks the path or the motor's handler")
  unless (all ((`elem` [0, filler]) . wordAt boot . fst) placed) (Left "the control's code is not in clear space")
  pure (Change motorTimeout 0xe92d4800 toFault : [Change at (wordAt boot at) word | (at, word) <- placed])
  where
    motorTimeout = 0xff3b3c
    code = 0xb35be0

-- | Whether the full-stack fault finds the shutter's word armed: the switch-off, or the lamp's frame.
data FullStack = Armed | Unarmed deriving (Eq, Show)

-- | A control over an image of `RootImage.shotChanges`: in place of the timeout handler of motor A, the interrupt stack is
-- filled down to `0x70000b00`, `sp` stands there, and a load from a no-access region aborts. Region 7 is off once the plain
-- image is loaded, so stock's setter `0x61c700` puts 4 KiB of it at `0x01450000`.
fullStackFaultChanges :: FullStack -> B.ByteString -> Either String [Change]
fullStackFaultChanges armed boot = do
  toFault <- jump motorTimeout code
  setRegion <- jump (code + 4 * 5) 0x61c700
  let arming =
        [ 0xe3001fc0, 0xe34410b2 -- r1 = 0x40b20fc0, the shutter's word
        , 0xe3a0020a -- mov r0, #0xa0000000: armed, due far ahead
        , 0xe5810000, 0xf57ff04f ] -- str r0, [r1]; dsb
      region =
        [ 0xe3a00007, 0xe3a02000 .|. 11 -- region 7, 4 KiB
        , 0xe3001000, 0xe3401145 -- r1 = 0x01450000
        , 0xe3a03000 -- r3 = 0: no access
        , setRegion .&. 0xffffff .|. 0xeb000000 -- bl
        , 0xf57ff04f, 0xf57ff06f ] -- dsb; isb
      placed = zip [code, code + 4 ..] (region ++ 0xf10c0080 -- cpsid i
        : [word | armed == Armed, word <- arming] ++
        [ 0xe1a0000d -- mov r0, sp
        , 0xe3001b00, 0xe3471000 -- r1 = 0x70000b00
        , 0xe5201004, 0xe1500001, 0x8afffffc -- str r1, [r0, #-4]!; cmp r0, r1; bhi the store
        , 0xe1a0d001 -- mov sp, r1
        , 0xe3a02000, 0xe3402145, 0xe5922000 ]) -- r2 = 0x01450000; ldr r2, [r2]
  unless (wordAt boot motorTimeout == 0xe92d4800 && wordAt boot faultEntry /= 0) (Left "the image lacks the path or the motor's handler")
  unless (wordAt boot 0x1964 == 0xe2477c03 && wordAt boot 0x1978 == 0xe2477c01) (Left "abort mode's stack does not start at 0x70000b00")
  unless (all ((== filler) . wordAt boot . fst) placed) (Left "the control's code is not in clear space")
  pure (Change motorTimeout 0xe92d4800 toFault : [Change at filler word | (at, word) <- placed])
  where
    motorTimeout = 0xff3b3c
    code = 0xb35b00

-- | Over an image of `overIdleParkChanges`: the witness's test terminal arms the charger's class before its `svc`. Refused in an
-- image with charger code, which would act on that word.
armedTerminalChanges :: B.ByteString -> Either String [Change]
armedTerminalChanges boot = do
  toIdle <- jump faultTail idleMoved
  unless (wordAt boot faultTail == toIdle && wordAt boot terminal == 0xef57544e && wordAt boot (terminal + 4) == 0xeafffffe) (Left "the image lacks the path behind the idle stage or the test terminal")
  unless (all ((== 0) . wordAt boot) [0xb27180, 0xb27184 .. 0xb277fc]) (Left "the image holds charger code")
  unless (all ((== filler) . wordAt boot . fst) placed) (Left "the control's code is not in clear space")
  toCode <- jump terminal code
  pure (Change terminal 0xef57544e toCode : [Change at filler word | (at, word) <- placed])
  where
    terminal = 0xb257c8
    code = 0xb35ac0
    placed = zip [code, code + 4 ..]
      [ 0xe300cfc8, 0xe344c0b2 -- r12 = 0x40b20fc8, the charger's word
      , 0xe3a0220a -- mov r2, #0xa0000000: armed, due far ahead
      , 0xe58c2000 -- str r2, [r12]
      , 0xf57ff04f -- dsb
      , 0xef57544e -- svc #0x57544e
      , 0xeafffffe ]
