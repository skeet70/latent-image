-- | Block C's two rungs: the photo's file (`saveChanges`) and, above it, its development (`developmentChanges`).
module Replacement.RootTask.PictureUnits (StockCode (..), SaveLinks (..), saveChanges, developmentChanges, parseEntries) where

import qualified ArmElf as E
import Control.Monad (forM, forM_, unless, when)
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.List (find)
import qualified Data.Map.Strict as M
import Data.Maybe (catMaybes, isNothing)
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.RootTask.InPlace (bothTrap)
import Replacement.RootTask.NandGuards (Change (..), branchTarget, jump, wordAt)
import Replacement.RootTask.WitnessPlacement (trapFill)

-- | Stock's images 4 and 5 and its plain image.
data StockCode = StockCode {stockImage4, stockImage5, stockPlain :: B.ByteString}

stockWord :: StockCode -> Word32 -> Maybe Word32
stockWord stock at = case [(base, image) | (base, image) <- images, at >= base, at - base + 4 <= fromIntegral (B.length image)] of
  (base, image) : _ -> Just (wordIn image (at - base))
  [] -> Nothing
  where
    images = [(0x61c400, stockImage4 stock), (0xbf1a00, stockImage5 stock), (0x1100000, stockPlain stock)]
    wordIn image offset = foldr (\i word -> word `shiftL` 8 .|. fromIntegral (B.index image (fromIntegral offset + i))) 0 [0 .. 3]

type Extent = (Word32, Word32)

-- | What the parent holds where a rung writes.
data Held = Stock | Traps | Link E.Elf

-- | The file's links. `numberingBefore` is the parent's.
data SaveLinks = SaveLinks {numberingBefore, numbering, fileMachine, exifWriter, nextName, saveFacade :: E.Elf}

numberingExtents, fileExtents, exifExtents, nextNameCall, nextNameSpace, facadeExtent, facadeSpace :: [Extent]
numberingExtents = [(0x70f790, 0x70f8b8), (0x70faa0, 0x7101e4), (0x71141c, 0x7115a4), (0x7159f8, 0x715a58), (0x716184, 0x71657c)]
fileExtents = [(0x11d5090, 0x11d5df8)]
exifExtents =
  [ (0x11c14f0, 0x11c1d18), (0x11c1e00, 0x11c1e7c), (0x11c2154, 0x11c2208), (0x11c2b50, 0x11c2b80), (0x11c2c40, 0x11c2cb8), (0x11c35f8, 0x11c36f8)
  , (0x11cda48, 0x11d0404), (0x11db098, 0x11db1ac) ]
nextNameCall = [(0x71a818, 0x71a81c)]
nextNameSpace = [(0xf08c00, 0xf09100)]
facadeExtent = [(facadeEntry, 0xe51b9c)]
facadeSpace = [(0xf09100, 0xf09594)]

-- | The file machine, the EXIF writer, the numbering that settles the next name after each photo, the next name itself and
-- the save facade. Stock develops.
saveChanges :: StockCode -> SaveLinks -> B.ByteString -> Either String [Change]
saveChanges stock links parent = concat <$> sequence
  [ placed "the numbering" [(Link (numberingBefore links), numberingExtents)] (numbering links)
  , placed "the file machine" [(Stock, fileExtents)] (fileMachine links)
  , placed "the EXIF writer" [(Stock, exifExtents)] (exifWriter links)
  , placed "the next name" [(Stock, nextNameCall), (Traps, nextNameSpace)] (nextName links)
  , placed "the save facade" [(Stock, facadeExtent), (Traps, facadeSpace)] (saveFacade links) ]
  where placed = place stock parent

-- | A link over what the parent holds at its places; a trap in every byte the link leaves out.
place :: StockCode -> B.ByteString -> String -> [(Held, [Extent])] -> E.Elf -> Either String [Change]
place stock parent name places elf = do
  forM_ (sections elf) $ \s -> unless (any (holds s) (concatMap snd places)) (Left (name ++ " links " ++ hex (E.sectionAddress s) ++ " outside its places"))
  concat <$> forM places (\(held, extents) -> do
    forM_ (concatMap wordsOf extents) $ \at -> unless (wordAt parent at `elem` expected held at)
      (Left (name ++ ": the parent holds " ++ hex (wordAt parent at) ++ " at " ++ hex at))
    pure (changesTo parent [(at, wordOver elf at) | at <- concatMap wordsOf extents]))
  where
    holds s (from, to) = E.sectionAddress s >= from && E.sectionAddress s + E.sectionSize s <= to
    expected held at = case held of
      Stock -> maybe [] pure (stockWord stock at)
      Traps -> [bothTrap]
      Link old -> [wordFilled fill old at | fill <- [bothTrap, trapFill]]

-- | Stock's entries that branch into development, with the names of what they reach.
parseEntries :: B.ByteString -> Either String [(Word32, String)]
parseEntries bytes = do
  rows <- forM [line | line <- C.lines bytes, not (B.null line), C.head line /= '#'] $ \line -> case C.split '\t' line of
    [at, name] | Just digits <- B.stripPrefix (C.pack "0x") at, [(value, "")] <- readHex (C.unpack digits), not (B.null name) -> Right (value, C.unpack name)
    _ -> Left ("an entry reads " ++ show line)
  when (M.size (M.fromList rows) /= length rows) (Left "an entry is listed twice")
  pure rows

-- | Where development lies, in stock's Wi-Fi code.
window :: Extent
window = (0x1300000, 0x13a0000)

facadeEntry :: Word32
facadeEntry = 0xe518c0

-- | Development in place of stock's, with its own save facade. Refused: a parent that has not closed stock's Wi-Fi code.
-- There stock's loader locks this space until the whole plain image has arrived, and whatever enters it before then faults.
developmentChanges :: StockCode -> E.Elf -> E.Elf -> [(Word32, String)] -> B.ByteString -> Either String [Change]
developmentChanges stock facade elf entries parent = do
  unless (map (wordAt parent) [0x61c1ac, 0x61c1e8] == [0x190000, 0xb0000]) (Left "the parent has not closed stock's Wi-Fi code")
  forM_ (find ((/= bothTrap) . wordAt parent) (wordsOf window)) $ \at -> Left ("the parent uses " ++ hex at)
  forM_ (namesWindow stock parent) $ \(at, to) -> Left ("the parent's code at " ++ hex at ++ " names " ++ hex to)
  let outside = [s | s <- sections elf, E.sectionAddress s < fst window || E.sectionAddress s + E.sectionSize s > snd window]
  forM_ outside $ \s -> Left ("development links " ++ hex (E.sectionAddress s))
  forM_ (facadeExtent ++ facadeSpace) $ \extent -> forM_ (wordsOf extent) $ \at ->
    unless (wordAt parent at == wordOver facade at) (Left ("the parent does not hold the save facade at " ++ hex at))
  branches <- forM entries $ \(at, name) -> do
    target <- maybe (Left ("development has no " ++ name)) Right (M.lookup name functions)
    unless (at == facadeEntry || Just (wordAt parent at) == stockWord stock at) (Left ("the parent holds other code at the entry " ++ hex at))
    (,) at <$> jump at target
  when (isNothing (lookup facadeEntry entries)) (Left "the save facade's entry is not listed")
  let body = [(at, wordOver elf at) | at <- wordsOf window]
      retired = [(at, bothTrap) | extent <- facadeExtent ++ facadeSpace, at <- wordsOf extent, at /= facadeEntry]
      changes = changesTo parent (body ++ retired ++ branches)
      strays = [(at, to) | Change at _ word <- changes, not (inside window at), Just to <- [branchTarget at word], (at, word) `notElem` branches || not (inside window to)]
  forM_ (take 1 strays) $ \(at, to) -> Left ("the branch at " ++ hex at ++ " leads to " ++ hex to)
  pure changes
  where
    functions = M.fromList [(E.symbolName s, E.symbolValue s) | s <- E.elfSymbols elf, inside window (E.symbolValue s)]

-- | The parent's own code that leads into the window: branches that are not stock's words, and any A32 @movw@ and @movt@ pair.
namesWindow :: StockCode -> B.ByteString -> [(Word32, Word32)]
namesWindow stock parent =
  [ (at, to) | code <- [(0x61c400, 0x7c0000), (0xbf1a00, 0xf90000), (0x1100000, 0x1290000)], at <- wordsOf code
  , let word = wordAt parent at, to <- catMaybes [if stockWord stock at == Just word then Nothing else branchTarget at word, pair at word], inside window to ]
  where
    pair at word
      | word .&. 0x0ff00000 /= 0x03400000 = Nothing
      | otherwise = case [low | back <- [1 .. 16], let low = wordAt parent (at - 4 * back), low .&. 0x0ff00000 == 0x03000000, low .&. 0xf000 == word .&. 0xf000] of
          low : _ -> Just (immediate word * 0x10000 .|. immediate low)
          [] -> Nothing
    immediate half = (half `shiftR` 4 .&. 0xf000) .|. (half .&. 0xfff)

inside :: Extent -> Word32 -> Bool
inside (from, to) at = at >= from && at < to

wordsOf :: Extent -> [Word32]
wordsOf (from, to) = [from, from + 4 .. to - 4]

changesTo :: B.ByteString -> [(Word32, Word32)] -> [Change]
changesTo parent new = [Change at old word | (at, word) <- new, let old = wordAt parent at, old /= word]

wordOver :: E.Elf -> Word32 -> Word32
wordOver = wordFilled bothTrap

-- | The link's word, a byte of @fill@ where it has none.
wordFilled :: Word32 -> E.Elf -> Word32 -> Word32
wordFilled fill elf at = foldr (\i word -> word `shiftL` 8 .|. maybe (fill `shiftR` (8 * i) .&. 0xff) fromIntegral (E.byteAt elf (at + fromIntegral i))) 0 [0 .. 3]

sections :: E.Elf -> [E.Section]
sections elf = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
