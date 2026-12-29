-- | Stock's one-word loops entered with the critical section held (`private-data/scratch/SilentStops/report.md` §5), by
-- the interrupt source whose handler runs them. `0x69cc3c` is not here: the witness's stack-guard thunk replaces it.
module Replacement.Witness.HeldLoops (LoopContext (..), loopUnit, heldLoops, heldLoopAt) where

import Data.List.NonEmpty (nonEmpty)
import qualified Data.List.NonEmpty as NE
import Data.Word (Word32)

data LoopContext = Source54 | Source57 | Source36 | Source102 | TaskContext deriving (Eq, Show, Enum, Bounded)

-- | The panic unit of a context's loops (`xm1_witness_panic::Unit`).
loopUnit :: LoopContext -> Word32
loopUnit context = 0x16 + fromIntegral (fromEnum context)

-- | A loop's panic line is its place here, from 1.
heldLoops :: LoopContext -> [Word32]
heldLoops context = case context of
  Source54 ->
    [ 0x6742d4, 0x688e84, 0x68b67c, 0xda265c, 0xda26dc, 0xda271c, 0xda275c, 0xda2cb4, 0xda30c0, 0xda3208, 0xda343c, 0xda35ec
    , 0xda36e8, 0xda3c20, 0xda4020, 0xda41a8, 0xda41e8, 0xda4228, 0xda468c, 0xda477c, 0xda47c0, 0xda4800, 0xda4840, 0xda4888 ]
  Source57 -> [0x6df054]
  Source36 -> [0xda97dc]
  Source102 -> [0xda9e8c]
  TaskContext -> [0xda98c8, 0x10371ac, 0x10378cc, 0x1037934, 0x1037a18]

-- | The loop a panic's unit and line name.
heldLoopAt :: Word32 -> Word32 -> Maybe Word32
heldLoopAt unit line = NE.head <$> nonEmpty
  [loop | context <- [minBound .. maxBound], loopUnit context == unit, (number, loop) <- zip [1 ..] (heldLoops context), number == line]
