-- | What in an image names an address. An owned link says which of its words are A32 code, Thumb code and data. Every other
-- word is read as an address, as an A32 branch and as the end of a register pair.
module Replacement.RootTask.AddressNames (How (..), Name (..), Link, readLink, mostlyHeld, addressNames, addressPairs, branchTarget) where

import qualified ArmElf as E
import Data.Bits (complement, shiftL, shiftR, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (isPrefixOf)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Replacement.RootTask.NandGuards (wordAt)
import Replacement.RootTask.WitnessPlacement (censusImages)

data How
  = Constant
  | Jump
  | Pair -- ^ A @movt@ with the last value its register's low half got before it.
  | EarlierPair -- ^ The @movt@ with a @movw@ before that one, which the code may come from too.
  deriving (Eq, Ord, Show)

-- | @nameAt@ is the site, @nameOf@ the address. @nameLinked@: the site is an owned link's.
data Name = Name {nameAt, nameOf :: Word32, nameHow :: How, nameLinked :: Bool} deriving (Eq, Ord, Show)

-- | An owned link: its bytes, and what they name.
data Link = Link {linkBytes :: [(Word32, B.ByteString)], linkNames :: [Name]}

data Content = A32 | Thumb | Data deriving (Eq, Show)

-- | What the link's mapping symbols say. Code before a section's first one belongs to no link.
readLink :: E.Elf -> Link
readLink elf = Link [(at, bytes) | (at, bytes, _) <- sections] (concat [part at bytes content from to | (at, bytes, parts) <- sections, (content, from, to) <- parts])
  where
    sections =
      [ (start, B.take (fromIntegral (end - start)) (B.drop (fromIntegral (E.sectionOffset s + start - E.sectionAddress s)) (E.elfBytes elf)), zipWith (\(from, content) to -> (content, from, to)) inside (map fst (drop 1 inside) ++ [end]))
      | s <- E.elfSections elf, E.sectionAllocated s, E.sectionType s == 1, E.sectionSize s > 0, let end = E.sectionAddress s + E.sectionSize s
      , let inside = if E.sectionExecutable s then M.toAscList (M.takeWhileAntitone (< end) (M.dropWhileAntitone (< E.sectionAddress s) marks)) else [(E.sectionAddress s, Data)]
      , (start, _) <- take 1 inside ]
    marks = M.fromList [(E.symbolValue s, content) | s <- E.elfSymbols elf, (mark, content) <- [("$a", A32), ("$t", Thumb), ("$d", Data)], mark `isPrefixOf` E.symbolName s]
    part base bytes content from to = case content of
      A32 -> a32Names base bytes from to
      Thumb -> thumbNames base bytes from to
      Data -> [linked at (wordAt bytes (at - base)) Constant | at <- [aligned from, aligned from + 4 .. to - 1], at + 4 <= to]
    aligned at = (at + 3) .&. complement 3

linked :: Word32 -> Word32 -> How -> Name
linked at address how = Name at address how True

-- | A32 code from @from@ to @to@ in @bytes@, which begin at @base@.
a32Names :: Word32 -> B.ByteString -> Word32 -> Word32 -> [Name]
a32Names base bytes from to = go M.empty [from, from + 4 .. to - 4]
  where
    go _ [] = []
    go lows (at : rest)
      | word .&. 0x0ff00000 == 0x03000000 = go (M.insert register (a32Immediate word) lows) rest
      | word .&. 0x0ff00000 == 0x03400000 = [linked at (a32Immediate word `shiftL` 16 .|. low) Pair | Just low <- [M.lookup register lows]] ++ go lows rest
      | otherwise = [linked at target Jump | Just target <- [if word >= 0xfa000000 then toThumb else branchTarget at word]] ++ go lows rest
      where
        word = wordAt bytes (at - base)
        register = word .&. 0xf000
        toThumb = (+ (word `shiftR` 23 .&. 2)) <$> branchTarget at (word .&. 0x0affffff .|. 0xe0000000)

a32Immediate :: Word32 -> Word32
a32Immediate word = (word `shiftR` 4 .&. 0xf000) .|. (word .&. 0xfff)

-- | Thumb code from @from@ to @to@ in @bytes@, which begin at @base@.
thumbNames :: Word32 -> B.ByteString -> Word32 -> Word32 -> [Name]
thumbNames base bytes = go M.empty
  where
    half at = fromIntegral (B.index bytes (fromIntegral (at - base))) .|. fromIntegral (B.index bytes (fromIntegral (at - base) + 1)) `shiftL` 8 :: Word32
    go :: M.Map Word32 Word32 -> Word32 -> Word32 -> [Name]
    go lows at to
      | at + 2 > to = []
      | first < 0xe800 = go (if first .&. 0xf800 == 0x2000 then M.insert (first `shiftR` 8 .&. 7) (first .&. 0xff) lows else lows) (at + 2) to
      | at + 4 > to = []
      | first .&. 0xfbf0 == 0xf240 && second < 0x8000 = go (M.insert register immediate lows) (at + 4) to
      | first .&. 0xfbf0 == 0xf2c0 && second < 0x8000 = [linked at (immediate `shiftL` 16 .|. low) Pair | Just low <- [M.lookup register lows]] ++ go lows (at + 4) to
      | otherwise = [linked at target Jump | first .&. 0xf800 == 0xf000, Just target <- [longBranch]] ++ go lows (at + 4) to
      where
        first = half at
        second = half (at + 2)
        register = second `shiftR` 8 .&. 15
        immediate = (first .&. 15) `shiftL` 12 .|. (first .&. 0x400) `shiftL` 1 .|. (second .&. 0x7000) `shiftR` 4 .|. second .&. 0xff
        -- B.W, BL and BLX
        longBranch
          | second .&. 0xd000 `elem` [0x9000, 0xd000] = Just (at + 4 + offset)
          | second .&. 0xd001 == 0xc000 = Just (((at + 4) .&. complement 3) + offset)
          | otherwise = Nothing
        sign = first `shiftR` 10 .&. 1
        joined place = 1 - ((second `shiftR` place .&. 1) `xor` sign)
        offset = (if sign == 1 then 0xff000000 else 0) .|. joined 13 `shiftL` 23 .|. joined 11 `shiftL` 22 .|. (first .&. 0x3ff) `shiftL` 12 .|. (second .&. 0x7ff) `shiftL` 1

-- | The runs of a link's words that the image holds.
heldRuns :: B.ByteString -> Link -> [(Word32, Word32)]
heldRuns image link = concat [runs [at | at <- [0, 4 .. fromIntegral (B.length bytes) - 4], holds base bytes at] base | (base, bytes) <- linkBytes link, base .&. 3 == 0]
  where
    holds base bytes at = toInteger base + toInteger at + 4 <= toInteger (B.length image) && wordAt image (base + at) == wordAt bytes at
    runs [] _ = []
    runs (at : rest) base = let (more, others) = follow (at + 4) rest in (base + at, base + more) : runs others base
    follow end (at : rest) | at == end = follow (end + 4) rest
    follow end rest = (end, rest)

-- | Whether the image holds at least half of the link's words.
mostlyHeld :: B.ByteString -> Link -> Bool
mostlyHeld image link = 2 * sum [to - from | (from, to) <- heldRuns image link] >= sum [fromIntegral (B.length bytes) | (_, bytes) <- linkBytes link]

-- | Every name in `censusImages`. A link speaks for the words that the image holds as linked.
addressNames :: [Link] -> B.ByteString -> [Name]
addressNames links image = S.toAscList (S.fromList (concat (zipWith heldNames links held))) ++ concatMap unlinked censusImages
  where
    held = map (M.fromList . heldRuns image) links
    heldNames link runs = [name | name <- linkNames link, all (`within` runs) [nameAt name, nameAt name + 2]]
    at `within` runs = maybe False ((at <) . snd) (M.lookupLE at runs)
    covered = M.unionsWith max held
    unlinked (base, size) = concat [read' base at | (from, to) <- gaps base (base + size) (M.toAscList covered), at <- [from, from + 4 .. to - 4]]
    gaps from end runs = case runs of
      (start, stop) : rest
        | stop <= from -> gaps from end rest
        | start < end -> [(from, start) | start > from] ++ gaps stop end rest
      _ -> [(from, end) | from < end]
    read' base at = Name at word Constant False
      : [Name at target Jump False | Just target <- [branchTarget at word]]
      ++ zipWith (\how address -> Name at address how False) (Pair : repeat EarlierPair) (addressPairs image base at word)
      where word = wordAt image at

-- | An A32 branch's target. `Nothing` for another word.
branchTarget :: Word32 -> Word32 -> Maybe Word32
branchTarget at word
  | word .&. 0x0e000000 /= 0x0a000000 || word >= 0xf0000000 = Nothing
  | otherwise = Just (at + 8 + 4 * field - (if field >= 0x800000 then 0x4000000 else 0))
  where field = word .&. 0xffffff

-- | The addresses an A32 @movt@ in the image at @base@ makes with each @movw@ to its register in the 16 words before it, the
-- nearest first. None for another word.
addressPairs :: B.ByteString -> Word32 -> Word32 -> Word32 -> [Word32]
addressPairs boot base at word
  | word .&. 0x0ff00000 /= 0x03400000 = []
  | otherwise = [ a32Immediate word `shiftL` 16 .|. a32Immediate low | back <- [1 .. min 16 ((at - base) `div` 4)], let low = wordAt boot (at - 4 * back)
                , low .&. 0x0ff00000 == 0x03000000, low .&. 0xf000 == word .&. 0xf000 ]
