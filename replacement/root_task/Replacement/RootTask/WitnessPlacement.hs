-- | Where the witness stages may place code: the fixed bank, the retired fill the lineage declares, and stock code
-- words no stock pointer addresses past their first word (G2's reference census). The spans placed in retired fill are
-- the stage report's `occupied`, which the retired-span stop cuts from its declarations.
module Replacement.RootTask.WitnessPlacement
  ( censusImages
  , checkWitnessPatches
  , panicSvc
  , stackGuardPark
  , stackGuardThunkWords
  , coreGateArm
  , coreGateWords
  , trapFill
  , witnessBankSpan
  , witnessRetiredRuns
  ) where

import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.Word (Word32)
import Numeric (showHex)
import qualified Replacement.ShimCheck.ReferenceCensus as Census

-- | The linker's trap fill, `udf #0xf00`.
trapFill :: Word32
trapFill = 0xe7f000f0

-- | The shared owned panic's `svc #0x57544e` (`xm1_witness_panic::SVC_IMMEDIATE`).
panicSvc :: Word32
panicSvc = 0xef57544e

-- | Stock `cpu_stack_guard_tick` (`0x69cc18`) parks in `b .` here after a failed check, in tick context inside
-- `dispatch_enter_nested_critical`, with the failing task id in `stackGuardTask`.
stackGuardPark, stackGuardTask, stackGuardUnit :: Word32
stackGuardPark = 0x69cc3c
stackGuardTask = 0x828094
stackGuardUnit = 0x10

-- | `xm1_witness_panic::halt(Unit::StackGuard, [stackGuardTask])`: `movw/movt r1`, `ldr r1, [r1]`, `mov r0`,
-- `panicSvc`, `b .`.
stackGuardThunkWords :: [Word32]
stackGuardThunkWords =
  [ 0xe3001000 .|. (stackGuardTask .&. 0xf000) `shiftL` 4 .|. stackGuardTask .&. 0xfff
  , 0xe3401000 .|. (stackGuardTask `shiftR` 12 .&. 0xf0000) .|. stackGuardTask `shiftR` 16 .&. 0xfff
  , 0xe5911000, 0xe3a00000 .|. stackGuardUnit, panicSvc, 0xeafffffe ]

-- | The gate the `bl` at `0x40cf4` calls, placed at `gate`. Image 4 installs its abort handlers on both cores
-- (`0x73bcb4..0x73bcd0`), so core 1's unclaimed aborts enter loader A's dispatcher. Core 0 (CP14 identity `0x4003`)
-- continues at `core0Entry`, r2 and r3 changed. Core 1 copies the 16 frame words at r4 and then the class in r5 to
-- domain B's record `0x400df0d8`, which core 0's leaf reads, and stops.
coreGateWords :: Word32 -> Word32 -> Either String [Word32]
coreGateWords gate core0Entry
  | (distance .&. 3) /= 0 || distance < -0x2000000 || distance > 0x1fffffc = Left ("no A32 branch from the core gate at 0x" ++ showHex gate "")
  | otherwise = Right
      [ 0xee122e10 -- mrc p14, 0, r2, c2, c0, 0
      , 0xe3043003 -- movw r3, #0x4003
      , 0xe1520003 -- cmp r2, r3
      , 0x0a000000 .|. fromInteger (distance `shiftR` 2) .&. 0xffffff -- beq core0Entry
      , 0xe30fc0dc -- movw r12, #0xf0dc
      , 0xe344c00d -- movt r12, #0x400d
      , 0xe8b403cf -- ldm r4!, {r0-r3, r6-r9}
      , 0xe8ac03cf -- stm r12!, {r0-r3, r6-r9}
      , 0xe89403cf -- ldm r4, {r0-r3, r6-r9}
      , 0xe88c03cf -- stm r12, {r0-r3, r6-r9}
      , 0xf57ff05f -- dmb sy
      , 0xe50c5024 -- str r5, [r12, #-0x24]
      , 0xeafffffe ]
  where
    distance = toInteger core0Entry - toInteger gate - 0x14

-- | Byte offset of the core-1 arm in `coreGateWords`.
coreGateArm :: Word32
coreGateArm = 0x10

-- | `xm1_trace_wire::witness_progress`'s code bank.
witnessBankSpan :: (Word32, Word32)
witnessBankSpan = (0xb25000, 0xb26000)

-- | The retired fill the witness stages place code in, as the lineage's manifests declare it: K2's run "blocks"
-- (`k2-cold-queues-sd.json`) and K1's domain-B timer extent (`k1-cold-timer-sd.json` `timer`).
witnessRetiredRuns :: [(Word32, Word32)]
witnessRetiredRuns = [(0x4b41c, 0x4bd4c), (0xd4a10, 0xd4eec)]

-- | The images G2's census scans (`emulation/s2-bounds/run-census-k1.sh`): loaders A and B, image 4, the fixed bank,
-- image 5 and the plain image, as base and length in the FFBOOT.
censusImages :: [(Word32, Word32)]
censusImages = [(0x40000, 0xdae0), (0xd0000, 0xdaa0), (0x61c400, 0x282800), (0xaca400, 0x127600), (0xbf1a00, 0x4f1e60),
  (0x1100000, 0x360000)]

wordAt :: B.ByteString -> Word32 -> Word32
wordAt bytes at = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (fromIntegral at + i))) 0 [0 .. 3]

-- | The `occupied` spans of code patches `(pc, bytes)` over `parent`: each patch inside `witnessRetiredRuns`, exactly
-- its bytes. Refused: a retired-fill patch over a word that is not `trapFill`; a patch outside the bank and the
-- retired runs that a word of `censusImages`, outside the patch, addresses at any byte but `pc` (G2's entry).
checkWitnessPatches :: B.ByteString -> [(Word32, B.ByteString)] -> Either String [(Word32, Word32)]
checkWitnessPatches parent patches
  | not (null hits) = Left ("stock words address witness patches: " ++ unwords
      [hex (Census.referenceSite h) ++ "->" ++ hex (Census.referenceTarget h) | h <- take 16 hits])
  | not (null unfilled) = Left ("witness code would replace retired words that are not the trap fill at " ++ unwords (map hex unfilled))
  | otherwise = Right [(pc, end pc bytes) | (pc, bytes) <- patches, inRetired (pc, bytes)]
  where
    end pc bytes = pc + fromIntegral (B.length bytes)
    within (low, high) (pc, bytes) = low <= pc && end pc bytes <= high
    inRetired patch = any (`within` patch) witnessRetiredRuns
    checked = [patch | patch <- patches, not (within witnessBankSpan patch), not (inRetired patch)]
    size = fromIntegral (B.length parent) :: Word32
    images = [(base, B.take (fromIntegral (min len (size - base))) (B.drop (fromIntegral base) parent)) | (base, len) <- censusImages, base < size]
    hits = if null checked then [] else Census.references (const False) images [Census.Extent pc pc (end pc bytes) | (pc, bytes) <- checked]
    unfilled = [at | patch@(pc, bytes) <- patches, inRetired patch, at <- [pc, pc + 4 .. end pc bytes - 4], wordAt parent at /= trapFill]
    hex at = "0x" ++ showHex at ""
