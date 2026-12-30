-- | Puts the fault path that switches outputs off (`//replacement/witness:witness-off-runs`) in an image with the K-form
-- witness: its three runs, and core 0's fault and tick calls sent through its entries to their old targets.
module Replacement.RootTask.SwitchOff (Run (..), runName, runStart, runSpace, stateBlock, switchOffChanges, hasSwitchOff) where

import Control.Monad (forM_, unless, when)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)

data Run = Entries | Tails | Body deriving (Eq, Show, Enum, Bounded)

-- | The section's name in the link.
runName :: Run -> String
runName run = case run of
  Entries -> "entries"
  Tails -> "tails"
  Body -> "body"

-- | Where `witness-off.ld` links a run, and the bytes it may take there.
runStart, runSpace :: Run -> Word32
runStart run = case run of
  Entries -> 0xb28600
  Tails -> faultTail
  Body -> 0xb27800
runSpace run = case run of
  Entries -> 0x1f8
  Tails -> 8
  Body -> 0x800

-- | `xm1_trace_wire::switch_off_progress`, start and bytes.
stateBlock :: (Word32, Word32)
stateBlock = (0xb20fc0, 0x40)

faultEntry, tickEntry, faultTail, tickTail :: Word32
faultEntry = 0xb28600
tickEntry = 0xb28604
faultTail = 0xb287f8
tickTail = 0xb287fc

-- | Core 0's calls in the K-form bank, each with its condition and the target `fault.rs` and `leaf.rs` give it.
faultCall, tickCall, core1Park :: Word32
faultCall = 0xb25028
tickCall = 0xb25008
core1Park = 0xd0cf4

-- | Whether both of core 0's calls enter the path, and its panic entry and body hold code.
hasSwitchOff :: B.ByteString -> Bool
hasSwitchOff boot = B.length boot >= 0x1040000
  && fmap (.&. 0xffffff) (jump faultCall faultEntry) == Right (wordAt boot faultCall .&. 0xffffff)
  && fmap (.&. 0xffffff) (jump tickCall tickEntry) == Right (wordAt boot tickCall .&. 0xffffff)
  && wordAt boot (runStart Entries + 8) `shiftR` 24 == 0xea && wordAt boot (runStart Body) /= 0

-- | The spans taken and the changes. Refused: a parent whose runs or state are not clear, whose two calls are not `bl` and
-- `bleq` into the bank, or whose core 1 reaches the bank's second fault entry.
switchOffChanges :: (Run -> B.ByteString) -> B.ByteString -> Either String ([(Word32, Word32)], [Change])
switchOffChanges linked boot = do
  unless (B.length boot >= 0x1040000) (Left "the image is shorter than its witness")
  forM_ [minBound .. maxBound] $ \run -> do
    let bytes = B.length (linked run)
    unless (bytes > 0 && bytes .&. 3 == 0 && bytes <= fromIntegral (runSpace run)) (Left ("the " ++ runName run ++ " run does not fit"))
    clear (runName run) (runStart run) (runSpace run)
  clear "state" (fst stateBlock) (snd stateBlock)
  when (wordAt boot core1Park /= 0xeafffffe) (Left "core 1's faults do not park, so the bank's second fault call needs a hook")
  leaf <- target 0x0b tickCall
  fault <- target 0xeb faultCall
  toFault <- jump faultCall faultEntry
  toTick <- jump tickCall tickEntry
  fromFault <- jump faultTail fault
  fromTick <- jump tickTail leaf
  let calls = [Change faultCall (wordAt boot faultCall) (toFault .&. 0xffffff .|. 0xeb000000), Change tickCall (wordAt boot tickCall) (toTick .&. 0xffffff .|. 0x0b000000)]
      code = [ Change at 0 word
             | run <- [Body, Entries, Tails], offset <- [0, 4 .. B.length (linked run) - 4]
             , let at = runStart run + fromIntegral offset
                   word | at == faultTail = fromFault
                        | at == tickTail = fromTick
                        | otherwise = wordAt (linked run) (fromIntegral offset)
             , word /= 0 ]
  pure ([(runStart run, runStart run + runSpace run) | run <- [Body, Entries, Tails]], calls ++ code)
  where
    clear name start size = unless (B.all (== 0) (B.take (fromIntegral size) (B.drop (fromIntegral start) boot)))
      (Left ("the " ++ name ++ " range at 0x" ++ showHex start " is not clear"))
    target condition at = do
      let word = wordAt boot at
          offset = word .&. 0xffffff
          to = at + 8 + (if offset >= 0x800000 then offset - 0x1000000 else offset) `shiftL` 2
      unless (word `shiftR` 24 == condition && to >= 0xb25000 && to < 0xb26000) (Left ("the word at 0x" ++ showHex at " is not the witness's call"))
      pure to
