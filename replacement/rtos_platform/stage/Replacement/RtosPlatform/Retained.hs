module Replacement.RtosPlatform.Retained
  ( ReferenceKind (..)
  , Reference (..)
  , retainedReferences
  , materializedCalls
  ) where

import qualified A32 as A
import Data.Bits ((.&.), (.|.), shiftL, shiftR, testBit)
import qualified Data.IntMap.Strict as M
import qualified Data.ByteString as B
import Data.Int (Int32)
import Data.Word (Word32)
import qualified FujiAF.UpdateContainer as U
import Replacement.RtosOwnFirst.Regions (Extent (..), GuestAddress (..), extentContains)

data ReferenceKind = DirectBranch | LiteralRead | PcAddress | WideAddress | AddressWord deriving (Eq, Show)

data Reference = Reference
  { referenceSource :: GuestAddress
  , referenceKind :: ReferenceKind
  , referenceBytes :: Extent
  } deriving (Eq, Show)

-- Code and data words may share a retained extent. Inspect both interpretations.
retainedReferences :: [Extent] -> [GuestAddress] -> [Extent] -> GuestAddress -> B.ByteString -> [Reference]
retainedReferences [] _ _ _ _ = []
retainedReferences carriers entries replaced (GuestAddress base) bytes =
  [ use
  | offset <- [0, 4 .. B.length bytes - 4]
  , let at = base + fromIntegral offset
        word = U.word32At bytes offset
        source = GuestAddress at
  , not (any (`extentContains` source) replacedHere)
  , (kind, target, count) <- (AddressWord, word, 4) : instructionReferences at word ++ wideReference at offset word
  , let physical = if target .&. 0xc0000000 == 0x40000000 then target .&. 0x3fffffff else target
        start = GuestAddress (if kind == DirectBranch then physical .&. 0xfffffffe else physical)
        end = GuestAddress (physical + count)
        use = Reference source kind (Extent start end)
  , end > start
  , kind == LiteralRead || start `notElem` entries
  , any (overlaps (referenceBytes use)) carriers
  ]
  where
    image = Extent (GuestAddress base) (GuestAddress (base + fromIntegral (B.length bytes)))
    replacedHere = filter (overlaps image) replaced
    overlaps (Extent start end) (Extent low high) = start < high && low < end
    wideReference at offset word
      | offset >= 4
      , not (any (`extentContains` GuestAddress (at - 4)) replacedHere)
      , A.MoveTop cond reg hi <- A.decode at word
      , A.MoveWide cond' reg' lo <- A.decode (at - 4) (U.word32At bytes (offset - 4))
      , cond == cond', reg == reg' = [(WideAddress, hi `shiftL` 16 .|. lo, 4)]
      | otherwise = []

-- The scan's extents contain instruction bytes only.
materializedCalls :: GuestAddress -> B.ByteString -> [Extent] -> [(GuestAddress, GuestAddress)]
materializedCalls (GuestAddress base) bytes = concatMap scan
  where
    word address
      | address >= base && toInteger address + 4 <= toInteger base + toInteger (B.length bytes) =
          Just (U.word32At bytes (fromIntegral (address - base)))
      | otherwise = Nothing
    scan (Extent (GuestAddress lo) (GuestAddress hi)) = go lo M.empty
      where
        go at values
          | toInteger at + 4 > toInteger hi = []
          | otherwise = case word at of
            Nothing -> []
            Just opcode ->
              let (next, found) = step at values (A.decode at opcode)
               in found ++ go (at + 4) next
    step at values instruction = case instruction of
      A.MoveWide cond (A.Reg dest) low -> (assign cond dest (Just low), [])
      A.MoveTop cond (A.Reg dest) high ->
        (assign cond dest (((high `shiftL` 16) .|.) . (.&. 0xffff) <$> M.lookup dest values), [])
      A.Load cond A.Word _ (A.Reg dest) reg (A.OffsetImmediate offset) A.OffsetOnly | reg == A.pc ->
        (assign cond dest (word (at + 8 + fromIntegral offset)), [])
      A.BranchExchange _ _ (A.Reg reg) ->
        (M.empty, [(GuestAddress at, GuestAddress target) | Just target <- [M.lookup reg values]])
      A.DataProcessing cond A.MOV _ (A.Reg dest) _ (A.ShiftedImmediate (A.Reg source) A.LSL 0) ->
        (assign cond dest (M.lookup source values), [])
      A.DataProcessing cond op _ (A.Reg dest) _ _ | op `notElem` [A.TST, A.TEQ, A.CMP, A.CMN] ->
        (assign cond dest Nothing, [])
      A.DataProcessing {} -> (values, [])
      A.Load _ width _ (A.Reg dest) (A.Reg reg) _ indexing ->
        (foldr M.delete values ([dest] ++ [dest + 1 | width == A.Dual] ++ [reg | indexing /= A.OffsetOnly]), [])
      A.Store _ _ _ (A.Reg reg) _ indexing ->
        (if indexing == A.OffsetOnly then values else M.delete reg values, [])
      A.Hint _ -> (values, [])
      _ -> (M.empty, [])
      where
        assign cond dest value = case (cond, value) of
          (A.Cond 14, Just constant) | dest /= 15 -> M.insert dest constant values
          _ -> M.delete dest values

instructionReferences :: Word32 -> Word32 -> [(ReferenceKind, Word32, Word32)]
instructionReferences at word = case A.decode at word of
  A.Branch _ _ target -> [(DirectBranch, target, 1)]
  A.Load _ width _ _ base (A.OffsetImmediate delta) indexing | base == A.pc ->
    [(LiteralRead, pc + if indexing == A.PostIndexed then 0 else fromIntegral delta, widthBytes width)]
  A.LoadMultiple _ base mode _ registers | base == A.pc ->
    let n = 4 * fromIntegral (length registers)
        start = case mode of
          A.IncrementAfter -> pc
          A.IncrementBefore -> pc + 4
          A.DecrementAfter -> pc + 4 - n
          A.DecrementBefore -> pc - n
     in [(LiteralRead, start, n)]
  A.DataProcessing _ op _ dest source (A.Immediate amount) | source == A.pc, op `elem` [A.ADD, A.SUB] ->
    [(if dest == A.pc then DirectBranch else PcAddress, if op == A.ADD then pc + amount else pc - amount, 4)]
  A.Rejected A.ThumbBranch ->
    let delta = ((fromIntegral ((word .&. 0xffffff) `shiftL` 8) :: Int32) `shiftR` 6) + if testBit word 24 then 2 else 0
     in [(DirectBranch, pc + fromIntegral delta, 1)]
  _ | word .&. 0x0e1f0000 == 0x0c1f0000 && word `shiftR` 28 /= 15 ->
      let delta = (word .&. 0xff) * 4
       in [(LiteralRead, if testBit word 23 then pc + delta else pc - delta, if testBit word 8 then 8 else 4)]
    | otherwise -> []
  where
    pc = at + 8
    widthBytes A.Byte = 1
    widthBytes A.Half = 2
    widthBytes A.Word = 4
    widthBytes A.Dual = 8
