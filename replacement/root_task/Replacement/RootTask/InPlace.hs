-- | Owned units published over their own stock extents in a flat FFBOOT, and what every such stage refuses.
module Replacement.RootTask.InPlace
  ( Placed (..)
  , placeOver
  , numberingPlaced
  , playbackPlaced
  , applyChanges
  , spins
  , serviceStops
  , routingBody
  , settingsExtents
  , settingsSpins
  , keepsStock
  , stockSpans
  , Unit (..)
  , timeServices
  , taskCreation
  , unitPlaced
  , unitHeldStock
  , strayBranches
  , lensAbsentOnly
  ) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import Data.Bits (shiftR, (.&.))
import qualified Data.ByteString as B
import Data.List (find, sortOn)
import Data.Maybe (fromMaybe)
import Data.Word (Word32, Word8)
import FujiAF.UpdateContainer (putWord32)
import Numeric (showHex)
import Replacement.DcfNumbering.Carrier (extentEnd, extentStart, inExtents)
import qualified Replacement.DcfNumbering.Carrier as Numbering
import qualified Replacement.PlainOverlay.Stage as Plain
import qualified Replacement.PlainOverlay.Unit as Plain
import Replacement.RootTask.NandGuards (Change (..), jump, wordAt)
import Replacement.RootTask.WitnessPlacement (censusImages, trapFill)

-- | A span's stock bytes and the owned bytes that replace them.
data Placed = Placed {placedStart :: Word32, placedStock :: B.ByteString, placedOwned :: B.ByteString}

-- | The changes that publish @placed@ in @boot@. Refused: a span the image does not hold as stock, and owned code that
-- can spin in place, except behind the shared panic's svc.
placeOver :: [Placed] -> B.ByteString -> Either String [Change]
placeOver placed boot = concat <$> mapM one placed
  where
    one (Placed start stock owned) = do
      unless (B.length stock == B.length owned && B.length stock `mod` 4 == 0) (Left ("the span at " ++ hex start ++ " changes length"))
      keepsStock [(start, stock)] boot
      forM_ [at | at <- spins start owned, at < start + 4 || wordAt owned (at - start - 4) /= panicCall] $ \at -> Left ("owned code spins at " ++ hex at)
      pure [ Change (start + fromIntegral at) old new
           | at <- [0, 4 .. B.length stock - 4]
           , let old = wordAt stock (fromIntegral at); new = wordAt owned (fromIntegral at), old /= new ]

-- | Refused: an image whose bytes at a span differ from the given ones.
keepsStock :: [(Word32, B.ByteString)] -> B.ByteString -> Either String ()
keepsStock held boot = forM_ held $ \(start, stock) -> do
  let found = B.take (B.length stock) (B.drop (fromIntegral start) boot)
  unless (found == stock) $ Left $ "the parent is not stock at "
    ++ maybe (hex start) (\at -> hex (start + fromIntegral at)) (find (\at -> B.indexMaybe found at /= B.indexMaybe stock at) [0 .. B.length stock - 1])

-- | The numbering unit (`//replacement/dcf_numbering`) over image 4, with a trap in every extent byte its ELF leaves
-- undefined.
numberingPlaced :: B.ByteString -> E.Elf -> B.ByteString -> Either String [Placed]
numberingPlaced image4 elf symbols = do
  let sections = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
      end = maximum (Numbering.linkedBase : [E.sectionAddress s + E.sectionSize s | s <- sections])
      linked = B.pack [fromMaybe 0 (E.byteAt elf a) | a <- [Numbering.linkedBase .. end - 1]]
  forM_ sections $ \s -> unless (all inExtents [E.sectionAddress s, E.sectionAddress s + E.sectionSize s - 1])
    (Left ("section " ++ E.sectionName s ++ " leaves the numbering extents"))
  staged <- Numbering.stageImage image4 linked symbols
  let slice bytes extent = B.take (fromIntegral (extentEnd extent - extentStart extent)) (B.drop (fromIntegral (extentStart extent - image4Base)) bytes)
      trapped extent = B.pack [if E.byteAt elf a == Nothing then trapByte a else byte
        | (a, byte) <- zip [extentStart extent ..] (B.unpack (slice staged extent))]
  pure [Placed (extentStart extent) (slice image4 extent) (trapped extent) | extent <- Numbering.extents]

-- | The playback machines (`//replacement/playback_actor`) over the plain image: the unit's extents and table rows.
playbackPlaced :: B.ByteString -> Plain.Unit -> E.Elf -> Either String [Placed]
playbackPlaced plain unit elf = do
  (staged, _) <- either (Left . show) Right (Plain.stagePlain plain [(unit, elf)])
  let slice bytes (Plain.Span start end) = B.take (fromIntegral (end - start)) (B.drop (fromIntegral (start - Plain.plainBase)) bytes)
  pure [Placed (Plain.spanStart s) (slice plain s) (slice staged s) | s <- Plain.unitSpans unit]

-- | A linked unit's stock code extents in image 4, the stock RAM its state takes, and its entries that other code calls.
data Unit = Unit {unitCode, unitState :: [(Word32, Word32)], unitEntries :: [Word32]}

-- | Tasks 6 and 9 with the timers, the delay and the interrupt attachment (`//replacement/time_services:in-place-image`).
timeServices :: Unit
timeServices = Unit
  { unitCode = [(0x64e918, 0x64ebd0), (0x69b1a0, 0x69c77c)]
  , unitState = [(0x954de4, 0x9552d4), (0x95ab1c, 0x95ada0)]
  , unitEntries = [0x64e918, 0x64eb20, 0x69b1a0, 0x69b228, 0x69b328, 0x69b7a4, 0x69b9c4, 0x69bdc0, 0x69c364, 0x69c3f8, 0x69c430, 0x69c4a4, 0x69c628] }

-- | Task creation and its storage release (`//replacement/task_submission:task-submission-image`).
taskCreation :: Unit
taskCreation = Unit {unitCode = [(0x725dd8, 0x72612c)], unitState = [], unitEntries = [0x725dd8, 0x726098]}

-- | The unit's link over its extents, `bothTrap` in each byte the link leaves undefined. Refused: a section outside the
-- unit's code or state, and state with initial values.
unitPlaced :: Unit -> B.ByteString -> E.Elf -> Either String [Placed]
unitPlaced unit image4 elf = do
  forM_ [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0] $ \s -> do
    let inside = any (\(from, to) -> E.sectionAddress s >= from && E.sectionAddress s + E.sectionSize s <= to)
        room = if E.sectionType s == 8 then unitState unit else unitCode unit
    unless (inside room) (Left ("section " ++ E.sectionName s ++ " leaves the unit's extents"))
  forM_ (unitEntries unit) $ \at -> unless (all (\i -> E.byteAt elf (at + i) /= Nothing) [0 .. 3]) (Left ("the link has no entry at " ++ hex at))
  pure [ Placed from stock (B.pack [fromMaybe (byteOf bothTrap a) (E.byteAt elf a) | a <- [from .. to - 1]])
       | ((from, to), (_, stock)) <- zip (unitCode unit) (unitStock unit image4), to > from ]

unitStock :: Unit -> B.ByteString -> [(Word32, B.ByteString)]
unitStock unit image4 = [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - image4Base)) image4)) | (from, to) <- unitCode unit]

-- | Refused: an image that is not stock in the unit's code.
unitHeldStock :: Unit -> B.ByteString -> B.ByteString -> Either String ()
unitHeldStock unit image4 = keepsStock (unitStock unit image4)

-- | The A32 branches in `censusImages`, outside the unit, to a word of its code that is not an entry: site and target.
strayBranches :: Unit -> B.ByteString -> [(Word32, Word32)]
strayBranches unit boot =
  [ (at, target) | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], not (inUnit at)
  , let w = wordAt boot at, w .&. 0x0e000000 == 0x0a000000, w < 0xf0000000
  , let field = w .&. 0xffffff; target = at + 8 + 4 * field - (if field >= 0x800000 then 0x4000000 else 0)
  , inUnit target, target `notElem` unitEntries unit ]
  where inUnit a = any (\(from, to) -> a >= from && a < to) (unitCode unit)

-- | Whether the image with this digest, or one it was staged from, was stamped `lens_absent_only`. A receipt is the
-- image's digest, its parent's and the stamp.
lensAbsentOnly :: [(String, String, Bool)] -> String -> Bool
lensAbsentOnly receipts = go (length receipts)
  where
    go 0 _ = False
    go left image = or [stamped || go (left - 1) parent | (owned, parent, stamped) <- receipts, owned == image]

applyChanges :: B.ByteString -> [Change] -> B.ByteString
applyChanges boot = B.concat . go 0 . sortOn changeAddress
  where
    go at [] = [B.drop (fromIntegral at) boot]
    go at (Change address _ new : rest) =
      B.take (fromIntegral (address - at)) (B.drop (fromIntegral at) boot) : putWord32 new : go (address + 4) rest

-- | The branches in @code@, linked at @base@, that close a loop of nothing but hints (`nop`, `yield`, `wfe`, `wfi`).
spins :: Word32 -> B.ByteString -> [Word32]
spins base code = [base + at | at <- [0, 4 .. size - 4], closes at (word at)]
  where
    size = fromIntegral (B.length code .&. (-4)) :: Word32
    word = wordAt code
    closes at w = w .&. 0x0f000000 == 0x0a000000 && w < 0xf0000000 && target >= 0 && target <= toInteger at
      && all (hint . word . fromInteger) (takeWhile (< toInteger at) [target, target + 4 ..])
      where
        offset = toInteger (w .&. 0xffffff)
        target = toInteger at + 8 + 4 * (if offset >= 0x800000 then offset - 0x1000000 else offset)
    hint w = w .&. 0xffffff00 == 0xe320f000

-- | The file service link's two spins as owned panics of `Unit::FileServiceCold`, with their source lines: the panic
-- handler, rewritten in place, and routing's full table of open handles, sent to three words at @thunk@.
serviceStops :: Word32 -> B.ByteString -> Word32 -> Either String [Change]
serviceStops thunk boot at
  | [word (at - 12), word (at - 8), word (at - 4), word at] == [0xe92d4800, 0xe1a0b00d, 0xe320f001, 0xeafffffd] = Right (panicAt (at - 12) 7)
  | word at == 0xeafffffe = do
      away <- jump at thunk
      Right (Change at (word at) away : panicAt thunk 237)
  | otherwise = Left ("the file service spins at " ++ hex at)
  where
    word = wordAt boot
    -- mov r1, #line; mov r0, #3; svc #xm1_witness_panic::SVC_IMMEDIATE
    panicAt start line = [Change pc (word pc) new | (pc, new) <- zip [start, start + 4 ..] [0xe3a01000 + line, 0xe3a00003, 0xef57544e]]

-- | Every span APP1 places code over, with its stock bytes: the routing body, numbering, the settings extents, and the
-- playback machines with their table rows.
stockSpans :: B.ByteString -> B.ByteString -> Plain.Unit -> [(Word32, B.ByteString)]
stockSpans image4 plain unit =
  [from image4Base image4 span' | span' <- routingBody : settingsExtents ++ [(extentStart e, extentEnd e) | e <- Numbering.extents]]
    ++ [from Plain.plainBase plain (Plain.spanStart s, Plain.spanEnd s) | s <- Plain.unitSpans unit]
  where from base bytes (low, high) = (low, B.take (fromIntegral (high - low)) (B.drop (fromIntegral (low - base)) bytes))

-- | Stock's mediamsg routing function, retired by its owned entry.
routingBody :: (Word32, Word32)
routingBody = (0x721578, 0x721744)

-- | The property service's two extents and the record store's.
settingsExtents :: [(Word32, Word32)]
settingsExtents = [(0x61e110, 0x6245f8), (0x624694, 0x6309c4), (0x6ac2b4, 0x6ae114)]

-- | The loops the settings links hold: the property service's panic handler and contract stop, and the record store's
-- contract stop.
settingsSpins :: [Word32]
settingsSpins = [0x62d108, 0x62e01c, 0x6ad69c]

image4Base :: Word32
image4Base = 0x61c400

trapByte :: Word32 -> Word8
trapByte = byteOf trapFill

-- | The byte at an address of memory filled with a word.
byteOf :: Word32 -> Word32 -> Word8
byteOf word at = fromIntegral (word `shiftR` (8 * fromIntegral (at .&. 3)))

-- | `udf` as an A32 word and as its low Thumb half.
bothTrap :: Word32
bothTrap = 0xe7f0def0

-- | `svc #xm1_witness_panic::SVC_IMMEDIATE`.
panicCall :: Word32
panicCall = 0xef57544e

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
