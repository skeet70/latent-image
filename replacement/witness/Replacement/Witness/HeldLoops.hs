-- | Stock's one-word loops that every path enters with the critical section held, by the interrupt source whose handler
-- runs them. `0x69cc3c` is not here: the witness's stack-guard thunk replaces it.
module Replacement.Witness.HeldLoops (LoopContext (..), loopUnit, heldLoops, heldLoopAt, heldLoopTable) where

import Data.Bits (shiftR, xor, (.&.))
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
    [0xda265c, 0xda26dc, 0xda271c, 0xda275c, 0xda4020, 0xda41a8, 0xda41e8, 0xda4228, 0xda4888]
  Source57 -> [0x6df054]
  Source36 -> [0xda97dc]
  Source102 -> [0xda9e8c]
  TaskContext -> [0xda98c8, 0x10371ac, 0x10378cc, 0x1037934, 0x1037a18]

-- | The loop a panic's unit and line name.
heldLoopAt :: Word32 -> Word32 -> Maybe Word32
heldLoopAt unit line = NE.head <$> nonEmpty
  [loop | context <- [minBound .. maxBound], loopUnit context == unit, (number, loop) <- zip [1 ..] (heldLoops context), number == line]

-- | The table's identity, which the held-loop stage's manifest carries and `witness-decode` prints beside a loop: FNV-1a
-- over each loop's unit, line and address.
heldLoopTable :: Word32
heldLoopTable = foldl mix 0x811c9dc5
  [ value `shiftR` place .&. 0xff
  | context <- [minBound .. maxBound], (line, loop) <- zip [1 ..] (heldLoops context)
  , value <- [loopUnit context, line, loop], place <- [0, 8, 16, 24] ]
  where mix hash byte = (hash `xor` byte) * 0x01000193
