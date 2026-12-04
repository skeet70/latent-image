module Replacement.RtosPlatform.Retained
  ( ReferenceKind (..)
  , Reference (..)
  , RelocationSymbol (..)
  , Relocated (..)
  , OwnedLink (..)
  , retainedReferences
  , ownedLink
  , parseOwnedLink
  , ownedReferences
  ) where

import qualified A32 as A
import qualified ArmElf as E
import Data.Bifunctor (first)
import Data.Bits ((.&.), (.|.), shiftL, shiftR, testBit)
import qualified Data.ByteString as B
import Data.Int (Int32)
import qualified Data.IntMap.Strict as M
import qualified Data.Set as S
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

data RelocationSymbol = SectionSymbol | AbsoluteSymbol deriving (Eq, Show)

data Relocated = Relocated
  { relocatedSite :: GuestAddress
  , relocatedTarget :: GuestAddress
  , relocatedKind :: ReferenceKind
  , relocatedSymbol :: RelocationSymbol
  } deriving (Eq, Show)

-- | The allocated bytes and relocations of one linked owned image.
data OwnedLink = OwnedLink
  { ownedSections :: [(GuestAddress, B.ByteString)]
  , ownedRelocations :: [Relocated]
  } deriving (Eq, Show)

-- | Requires an image linked with --emit-relocs. Targets include the addend held in the linked bytes.
ownedLink :: E.Elf -> Either String OwnedLink
ownedLink elf = do
  records <- E.relocationRecords elf
  resolved <- E.addressRelocations elf
  let symbolKind symbol = if E.symbolSection symbol == E.Absolute then AbsoluteSymbol else SectionSymbol
  pure OwnedLink
    { ownedSections =
        [ (GuestAddress (E.sectionAddress s), B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionOffset s)) (E.elfBytes elf)))
        | s <- E.elfSections elf, E.sectionAllocated s, E.sectionType s == 1 ]
    , ownedRelocations =
        [ Relocated (GuestAddress site) (GuestAddress target)
            (if kind == E.DirectReference then DirectBranch else AddressWord) (symbolKind symbol)
        | E.AddressRelocation site target kind symbol <- resolved ]
          ++ [ Relocated (GuestAddress (E.relocationSite r)) (GuestAddress target) kind (symbolKind (E.relocationSymbol r))
             | r <- records, E.relocationType r `elem` [4, 58]
             , (kind, target, _) <- take 1 (instructionReferences (E.relocationSite r) (E.relocationContent r)) ]
    }

parseOwnedLink :: B.ByteString -> Either String OwnedLink
parseOwnedLink bytes = ownedLink =<< E.parseElf bytes

-- | Absolute addresses owned code holds: relocations to absolute symbols, unrelocated words,
-- out-of-section branches and PC-relative loads, and every value a register receives from
-- unrelocated MOVW/MOVT, literal loads, MOV and ADD/SUB of an immediate within straight-line code.
-- A call keeps r4-r11; barriers, CPS and coprocessor transfers keep every register they do not write.
-- A value derived from the PC counts only once it leaves its section.
ownedReferences :: OwnedLink -> [Reference]
ownedReferences (OwnedLink sections relocations) =
  [reference site kind target | Relocated site (GuestAddress target) kind AbsoluteSymbol <- relocations]
    ++ concatMap constants sections
  where
    relocated = S.fromList (map relocatedSite relocations)
    unrelocated at = not (S.member (GuestAddress at) relocated)
    constants (GuestAddress base, bytes) =
      [ reference (GuestAddress at) kind target
      | offset <- [0, 4 .. B.length bytes - 4]
      , let at = base + fromIntegral offset
            word = U.word32At bytes offset
      , unrelocated at
      , (kind, target) <- (AddressWord, word) : outward at word
      ] ++ registers base (M.empty :: M.IntMap (Word32, ReferenceKind)) 0
      where
        top = toInteger base + toInteger (B.length bytes)
        outside target = target < base || toInteger target >= top
        outward at word = [(kind, target) | (kind, target, _) <- instructionReferences at word, kind `elem` [DirectBranch, LiteralRead], outside target]
        pool address
          | address >= base && toInteger address + 4 <= top && unrelocated address = Just (U.word32At bytes (fromIntegral (address - base)), WideAddress)
          | otherwise = Nothing
        registers at values offset
          | offset + 4 > B.length bytes = []
          | otherwise =
              let word = U.word32At bytes offset
                  (next, formed) = step at values word (if unrelocated at then A.decode at word else A.Rejected A.Unadmitted)
               in [ reference (GuestAddress at) kind value
                  | Just (value, kind) <- [formed], kind == WideAddress || outside value ]
                    ++ registers (at + 4) next (offset + 4)
        step at values word instruction = case instruction of
          A.MoveWide cond (A.Reg dest) low -> assign cond dest (Just (low, WideAddress))
          A.MoveTop cond (A.Reg dest) high -> assign cond dest (first (((high `shiftL` 16) .|.) . (.&. 0xffff)) <$> M.lookup dest values)
          A.Load cond A.Word _ (A.Reg dest) reg (A.OffsetImmediate offset) A.OffsetOnly | reg == A.pc ->
            assign cond dest (pool (at + 8 + fromIntegral offset))
          A.DataProcessing cond A.MOV _ (A.Reg dest) _ (A.ShiftedImmediate (A.Reg source) A.LSL 0) -> assign cond dest (M.lookup source values)
          A.DataProcessing cond op _ (A.Reg dest) (A.Reg source) (A.Immediate amount) | op `elem` [A.ADD, A.SUB] ->
            let adjust = if op == A.ADD then (+ amount) else subtract amount
             in assign cond dest (if source == 15 then Just (adjust (at + 8), PcAddress) else first adjust <$> M.lookup source values)
          A.DataProcessing cond op _ (A.Reg dest) _ _ | op `notElem` [A.TST, A.TEQ, A.CMP, A.CMN] -> assign cond dest Nothing
          A.DataProcessing {} -> (values, Nothing)
          A.Load _ width _ (A.Reg dest) (A.Reg reg) _ indexing ->
            (foldr M.delete values ([dest] ++ [dest + 1 | width == A.Dual] ++ [reg | indexing /= A.OffsetOnly]), Nothing)
          A.Store _ _ _ (A.Reg reg) _ indexing -> (if indexing == A.OffsetOnly then values else M.delete reg values, Nothing)
          A.LoadMultiple _ (A.Reg block) _ writeback loaded | A.pc `notElem` loaded ->
            (foldr M.delete values ([r | A.Reg r <- loaded] ++ [block | writeback]), Nothing)
          A.StoreMultiple _ (A.Reg block) _ writeback _ -> (if writeback then M.delete block values else values, Nothing)
          A.Branch _ True _ -> (callClobbers, Nothing)
          A.BranchExchange _ True _ -> (callClobbers, Nothing)
          A.ReadStatus _ (A.Reg dest) -> (M.delete dest values, Nothing)
          A.Compute _ written -> (foldr M.delete values [r | A.Reg r <- written], Nothing)
          A.ZeroExtend _ (A.Reg dest) _ _ _ -> (M.delete dest values, Nothing)
          A.Multiply _ (A.Reg dest) _ _ _ -> (M.delete dest values, Nothing)
          A.WriteApplicationFlags {} -> (values, Nothing)
          A.Hint _ -> (values, Nothing)
          A.Rejected A.Barrier -> (values, Nothing)
          A.Rejected A.InterruptMask -> (values, Nothing)
          A.Rejected (A.Coprocessor _) -> (foldr M.delete values (coprocessorWrites word), Nothing)
          _ -> (M.empty, Nothing)
          where
            callClobbers = foldr M.delete values [0, 1, 2, 3, 12, 14]
            assign cond dest value = case (cond, value) of
              (A.Cond 14, Just constant) | dest /= 15 -> (M.insert dest constant values, Just constant)
              _ -> (M.delete dest values, Nothing)
    reference source kind target =
      let physical = if target .&. 0xc0000000 == 0x40000000 then target .&. 0x3fffffff else target
          start = if kind == DirectBranch then physical .&. 0xfffffffe else physical
       in Reference source kind (Extent (GuestAddress start) (GuestAddress (start + if kind == DirectBranch then 1 else 4)))

-- | Core registers a coprocessor transfer writes: MRC Rt (APSR when Rt is the PC), MRRC Rt and Rt2,
-- and the base of an LDC/STC with writeback.
coprocessorWrites :: Word32 -> [Int]
coprocessorWrites word
  | word .&. 0x0f000010 == 0x0e000010 = [rt | testBit word 20, rt /= 15]
  | word .&. 0x0fe00000 == 0x0c400000 = if testBit word 20 then [rt, rn] else []
  | word .&. 0x0e000000 == 0x0c000000 = [rn | testBit word 21]
  | otherwise = []
  where
    rt = fromIntegral ((word `shiftR` 12) .&. 15)
    rn = fromIntegral ((word `shiftR` 16) .&. 15)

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
