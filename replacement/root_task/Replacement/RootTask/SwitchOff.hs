-- | Puts the fault path that switches outputs off (`//replacement/witness:witness-off-runs`) in an image with the K-form
-- witness: its three runs, and core 0's fault and tick calls sent through its entries to their old targets.
module Replacement.RootTask.SwitchOff (Run (..), runName, runStart, runSpace, stateBlock, tickTail, switchOffChanges, installedTickTarget, armedFaultChanges) where

import Control.Monad (forM_, unless)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, call, jump, wordAt)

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
  Ticks -> 0xb35900
runSpace run = case run of
  Entries -> 0x1f8
  Tails -> 8
  Body -> 0x800
  Core1 -> 0x100
  Ticks -> 0x300

-- | `xm1_trace_wire::switch_off_progress`, start and bytes.
stateBlock :: (Word32, Word32)
stateBlock = (0xb20fc0, 0x40)

faultEntry, tickEntry, faultTail, tickTail :: Word32
faultEntry = 0xb28600
tickEntry = 0xb28604
faultTail = 0xb287f8
tickTail = 0xb287fc

-- | Core 0's calls in the K-form bank, each with its condition and the target `fault.rs` and `leaf.rs` give it.
faultCall, tickCall :: Word32
faultCall = 0xb25028
tickCall = 0xb25008

-- | Core 1's fault park, core 0's tick exit, and the compares of core 1's leaf and of the shared wait loop.
core1Park, tickExit, leafCompare, waitCompare :: Word32
core1Park = 0xd0cf4
tickExit = 0x40b58
leafCompare = 0xb2ac58
waitCompare = 0xb2a0e0

-- | The `Core1` run's entries (`off_stubs.rs`), and the filler of its and `Ticks`' range in an image whose core 1 has its own witness.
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
    holds (if own && run `elem` [Core1, Ticks] then filler else 0) (runName run) (runStart run) (runSpace run)
  holds 0 "state" (fst stateBlock) (snd stateBlock)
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

-- | Where core 0's tick goes after the path's check, in an image that has the path of this link whole: every run, the fault
-- and tick calls into it, and in an image with core 1's own witness its three hooks.
installedTickTarget :: (Run -> B.ByteString) -> B.ByteString -> Either String Word32
installedTickTarget linked boot = do
  unless (B.length boot >= 0x1040000) (Left "the image is shorter than its witness")
  toWitness <- jump core1Park 0xb2a00c
  let own = wordAt boot core1Park == toWitness
  forM_ ([Body, Entries, Ticks] ++ [Core1 | own]) $ \run ->
    unless (not (B.null (linked run)) && linked run `B.isPrefixOf` B.drop (fromIntegral (runStart run)) boot) (Left ("the image lacks the fault path's " ++ runName run ++ " run"))
  faultHook <- call faultCall faultEntry
  tickHook <- jump tickCall tickEntry
  hooks <- mapM (\(at, to) -> (,) at <$> jump at to) [(tickExit, watchedTick), (leafCompare, core1Leaf), (waitCompare, core1Wait)]
  let wanted = (faultCall, faultHook) : if own then hooks else [(tickCall, tickHook .&. 0xffffff .|. 0x0b000000)]
  forM_ wanted $ \(at, word) -> unless (wordAt boot at == word) (Left ("the word at 0x" ++ showHex at " does not enter the fault path"))
  case branchTarget tickTail (wordAt boot tickTail) of
    Just target | wordAt boot tickTail `shiftR` 24 == 0xea && (if own then target == 0xb2a040 else target >= 0xb25000 && target < 0xb26000) -> pure target
    _ -> Left "the fault path's tick does not end in the witness"

-- | A control over an image with the path: the shutter's word is armed and an undefined instruction runs in place of the
-- timeout handler of the shutter's motor A at the start of live view, with the motor still driven.
armedFaultChanges :: B.ByteString -> Either String [Change]
armedFaultChanges boot = do
  toFault <- jump motorTimeout code
  let words' =
        [ 0xe3001fc0, 0xe34410b2 -- r1 = 0x40b20fc0, the shutter's word
        , 0xe3a0020a -- mov r0, #0xa0000000: armed, due far ahead
        , 0xe5810000 -- str r0, [r1]
        , 0xf57ff04f -- dsb
        , 0xe7f000f0 ] -- udf #0
      placed = zip [code, code + 4 ..] words'
  unless (wordAt boot motorTimeout == 0xe92d4800 && wordAt boot faultCall `shiftR` 24 == 0xeb && wordAt boot faultEntry /= 0) (Left "the image lacks the path or the motor's handler")
  unless (all ((== 0) . wordAt boot . fst) placed) (Left "the control's code is not in clear space")
  pure (Change motorTimeout 0xe92d4800 toFault : [Change at 0 word | (at, word) <- placed])
  where
    motorTimeout = 0xff3b3c
    code = 0xb35be0
