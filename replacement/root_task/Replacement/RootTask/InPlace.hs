-- | Owned units published over their own stock extents in a flat FFBOOT, and what every such stage refuses.
module Replacement.RootTask.InPlace
  ( Placed (..)
  , placeOver
  , trapsOver
  , linkedInto
  , trapRuns
  , bothTrap
  , closedStart
  , numberingPlaced
  , playbackPlaced
  , cardReadExtents
  , cardReadPlaced
  , cardWriteExtent
  , cardHostPlaced
  , cardWithWritePlaced
  , applyChanges
  , spins
  , serviceStops
  , routingBody
  , settingsExtents
  , liveViewPlaced
  , keepsStock
  , stockSpans
  , StockImage (..)
  , Unit (..)
  , Branch (..)
  , timeServices
  , taskCreation
  , serialPort
  , input
  , clocks
  , adc
  , clockChip
  , lamps
  , television
  , calendar
  , keySounds
  , silentSound, faceSearch
  , LampControl (..)
  , lampControls
  , lampControl
  , imageInput
  , imageStatistics
  , withImage5
  , imageLevels
  , imageOutputs
  , imageParameters
  , imagePage11
  , imageSensorClocks
  , imageSensorSupply
  , windowConverter
  , developmentDrivers
  , timerChannels
  , kernelWrappers
  , startUp
  , flickerDetector
  , outputTask, panelTask
  , loadedAreas
  , captureFloor
  , exposureEvaluation
  , exposureLight
  , whiteBalance
  , exposureCorrection
  , shotBalance
  , shotTargets
  , frameMeasurement
  , frameEvaluation
  , frameBalance
  , loaderHooks
  , loaderServicesA
  , loaderServicesB
  , loaderStart
  , peerStart
  , Stock (..)
  , startStock
  , unitPlaced
  , unitRelinked
  , linkOverEntries
  , unitHeldStock
  , StackLimit (..)
  , overLimit
  , strayBranches
  , strayPointers
  , stateNames
  , excluded
  , stagedFrom
  , CreationControl (..)
  , creationControls
  , creationControl
  ) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import Data.Bits (shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (find, partition, sort, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe)
import Data.Word (Word32, Word8)
import qualified EngineStack as Stack
import FujiAF.UpdateContainer (putWord32)
import Numeric (showHex)
import Replacement.DcfNumbering.Carrier (extentEnd, extentStart, inExtents)
import qualified Replacement.DcfNumbering.Carrier as Numbering
import Replacement.FixedImage.Layout (imageBase)
import Replacement.FixedImage.Record (Publication (..), reservationPublications)
import qualified Replacement.PlainOverlay.Stage as Plain
import qualified Replacement.PlainOverlay.Unit as Plain
import Replacement.RootTask.AddressNames (How (..), Link, Name (..), addressNames, branchTarget)
import Replacement.RootTask.NandGuards (Change (..), call, jump, wordAt)
import Replacement.RootTask.WitnessPlacement (trapFill)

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
  unless (found == stock) $ Left $ "the image is not stock at "
    ++ maybe (hex start) (\at -> hex (start + fromIntegral at)) (find (\at -> B.indexMaybe found at /= B.indexMaybe stock at) [0 .. B.length stock - 1])

-- | Traps over the pieces of a list of `START END` lines. Each of @images@ is a base and stock's bytes there. Refused: a
-- list that is not ascending, disjoint and 4-aligned, and a piece that no image holds whole.
trapsOver :: [(Word32, B.ByteString)] -> String -> Either String [Placed]
trapsOver images text = do
  pieces <- mapM piece [row | row <- map words (lines text), not (null row), take 1 (concat row) /= "#"]
  unless (not (null pieces) && and (zipWith (\(_, end) (start, _) -> end <= start) pieces (drop 1 pieces))) (Left "the pieces are not ascending and disjoint")
  mapM trap pieces
  where
    piece row = case [value | field <- row, (value, "") <- reads field] of
      [start, end] | length row == 2, start < end, (start .|. end) .&. 3 == 0 -> Right (start, end)
      _ -> Left ("not a piece: " ++ unwords row)
    trap (start, end) = case [B.take size (B.drop at bytes) | (base, bytes) <- images, start >= base, let at = fromIntegral (start - base); size = fromIntegral (end - start), at + size <= B.length bytes] of
      [stock] -> Right (Placed start stock (B.pack [byteOf bothTrap at | at <- [start .. end - 1]]))
      _ -> Left ("no single image holds the piece at " ++ hex start)

-- | The link's bytes over the pieces. Refused: a section that does not lie in one piece.
linkedInto :: E.Elf -> [Placed] -> Either String [Placed]
linkedInto elf placed = do
  forM_ sections $ \s -> unless (any (holds s) placed) (Left ("section " ++ E.sectionName s ++ " leaves the pieces"))
  pure [if any (`holds` p) sections then p {placedOwned = B.pack [fromMaybe byte (E.byteAt elf at) | (at, byte) <- zip [placedStart p ..] (B.unpack (placedOwned p))]} else p | p <- placed]
  where
    sections = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
    holds s p = E.sectionAddress s >= placedStart p && E.sectionAddress s + E.sectionSize s <= placedStart p + fromIntegral (B.length (placedOwned p))

-- | The stretches of trap words in the pieces.
trapRuns :: [Placed] -> [(Word32, Word32)]
trapRuns = concatMap (\p -> go (placedStart p) (placedOwned p))
  where
    go at bytes
      | B.length bytes < 4 = []
      | traps > 0 = (at, at + traps) : go (at + traps) (B.drop (fromIntegral traps) bytes)
      | otherwise = let kept = 4 * stretch (/= bothTrap) in go (at + kept) (B.drop (fromIntegral kept) bytes)
      where
        traps = 4 * stretch (== bothTrap)
        stretch wanted = fromIntegral (length (takeWhile (wanted . wordAt bytes) [0, 4 .. fromIntegral (B.length bytes) - 4]))

-- | Overlay 47's constructors without those of the search, `wificont`, `netdrvsub` and `netdrv` tasks, and the loader's
-- total and overlay 47's length cut to the end of what stays.
-- @plain@ is stock's plain image.
closedStart :: B.ByteString -> Either String [Change]
closedStart plain = do
  unless (all (`elem` constructors) closed && length constructors == 14) (Left "stock's constructor list differs")
  pure ([Change at old new | (at, old, new) <- zip3 [constructorList, constructorList + 4 ..] constructors (filter (`notElem` closed) constructors ++ replicate (length closed) 0), old /= new]
    ++ [Change 0x61c1ac 0x360000 0x190000, Change 0x61c1e8 0x26a5e0 0xb0000])
  where
    constructorList = 0x11e0000
    constructors = takeWhile (/= 0) [wordAt plain (at - Plain.plainBase) | at <- [constructorList, constructorList + 4 ..]]
    closed = [0x125f16c, 0x1274628, 0x13e4d98, 0x13ed5c0]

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

-- | The steady live view (`//replacement/live_view:image`): its code over the traps of a range that the closed requests
-- left, a branch at each of stock's entries, and a call through the range at the two places that start the readout before a
-- callback is registered. Refused: a section elsewhere, and one of these words that the link lacks or that is no branch
-- into the range.
-- @image5@ is stock's.
liveViewPlaced :: B.ByteString -> E.Elf -> Either String [Placed]
liveViewPlaced image5 elf = do
  forM_ sections $ \s -> unless (any (holds s) places) (Left ("section " ++ E.sectionName s ++ " leaves the live view's range and entries"))
  forM_ [(at, 0xea) | at <- entries] $ uncurry entersRange
  forM_ [(at, 0xeb) | at <- gates] $ uncurry entersRange
  pure (code : [Placed at (B.take 4 (B.drop (fromIntegral (at - stockBase Image5)) image5)) (linked at 4) | at <- entries ++ gates])
  where
    entries = [0x10289ec, 0x1028a80, 0x1028c4c, 0x1029584, 0x1029d00, 0x102a058, 0x102d1d8, 0x102d4e8, 0x1031928, 0x1031ad4, 0x1031b78, 0x1031c54, 0x1031ca8, 0x1031dc0, 0x103243c, 0x10324e8, 0x1033344, 0x103357c, 0x1033844, 0x1033b90, 0x1033e00, 0x1033e40, 0x1033ee8]
    range@(start, end) = (0x13c2000, 0x13c8000)
    gates = [0x1032a98]
    places = range : [(at, at + 4) | at <- entries ++ gates]
    entersRange at kind = case E.wordAt elf at of
      Just word | word `shiftR` 24 == kind, Just target <- E.directBranchTarget at word, target >= start, target < end -> Right ()
      _ -> Left ("the link does not enter the range from " ++ hex at)
    sections = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
    holds s (from, to) = E.sectionAddress s >= from && E.sectionAddress s + E.sectionSize s <= to
    trapped = B.pack [byteOf bothTrap at | at <- [start .. end - 1]]
    linked from size = B.pack [fromMaybe (byteOf bothTrap at) (E.byteAt elf at) | at <- [from .. from + size - 1]]
    code = Placed start trapped (linked start (end - start))

-- | A branch at a site into a range, end exclusive, and what it does there.
data Branch = Branch {branchSite :: Word32, branchInto :: (Word32, Word32), branchDoes :: String}
-- | Stock's sector read, then the bodies of the file service's retired position and select workers behind their entry
-- branches.
cardReadExtents :: [(Word32, Word32)]
cardReadExtents = [(0x6f4910, 0x6f4b2c), (0x718de8, 0x719098), (0x71909c, 0x719614)]

-- | The sector read (`//replacement/card_host`) over image 4, with `udf #0xde0` in every extent word its ELF leaves
-- undefined, and the spans its sections occupy.
cardReadPlaced :: B.ByteString -> E.Elf -> Either String ([Placed], [(Word32, Word32)])
cardReadPlaced = placedIn cardReadExtents

-- | Stock's sector write.
cardWriteExtent :: (Word32, Word32)
cardWriteExtent = (0x6f45d4, 0x6f4910)

-- | The link of the sector read and write over the link of the read alone, which the parent holds, and over stock's write.
cardHostPlaced :: B.ByteString -> E.Elf -> E.Elf -> Either String ([Placed], [(Word32, Word32)])
cardHostPlaced image4 readElf elf = do
  (held, _) <- cardReadPlaced image4 readElf
  (placed, sections) <- cardWithWritePlaced image4 elf
  let before p = fromMaybe (placedStock p) (lookup (placedStart p) [(placedStart h, placedOwned h) | h <- held])
  pure ([p {placedStock = before p} | p <- placed], sections)

-- | The same link over stock alone.
cardWithWritePlaced :: B.ByteString -> E.Elf -> Either String ([Placed], [(Word32, Word32)])
cardWithWritePlaced = placedIn (cardWriteExtent : cardReadExtents)

placedIn :: [(Word32, Word32)] -> B.ByteString -> E.Elf -> Either String ([Placed], [(Word32, Word32)])
placedIn extents image4 elf = do
  let sections = [(E.sectionAddress s, E.sectionAddress s + E.sectionSize s) | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
  forM_ sections $ \(low, high) -> unless (any (\(start, end) -> start <= low && high <= end) extents)
    (Left ("the section at " ++ hex low ++ " leaves the sector read's extents"))
  pure ( [ Placed start (B.take (fromIntegral (end - start)) (B.drop (fromIntegral (start - image4Base)) image4))
             (B.pack [fromMaybe (unusedByte at) (E.byteAt elf at) | at <- [start .. end - 1]])
         | (start, end) <- extents ]
       , sections )
  where unusedByte at = fromIntegral ((0xe7f0def0 :: Word32) `shiftR` (8 * fromIntegral (at .&. 3)))

-- | The stock image a unit replaces code in.
data StockImage = LoaderA | LoaderB | Image4 | Image5 deriving (Eq, Show)

stockBase :: StockImage -> Word32
stockBase LoaderA = 0x40000
stockBase LoaderB = 0xd0000
stockBase Image4 = image4Base
stockBase Image5 = 0xbf1a00

-- | A linked unit's stock code extents, the stock RAM its state takes, its entries that other code calls, and the words of
-- its code that the parent and the twin hold for a guard. The unit also relies on stock at @unitReliesOn@. @unitPointers@
-- are the words that name its code past its entries, or read as a branch there, and stay: site and address. @unitTables@
-- are extents whose words may all do so. @unitNumbers@ are such addresses that the data of owned links holds as numbers.
-- @unitShares@ are the words of its state that code outside it names. The parent may hold none of @unitExcludes@. No entry
-- goes deeper than @unitStack@ allows.
data Unit = Unit {unitImage :: StockImage, unitCode, unitState :: [(Word32, Word32)], unitEntries, unitShares :: [Word32], unitGuarded :: [Change], unitReliesOn, unitPointers, unitTables :: [(Word32, Word32)], unitNumbers :: [Word32], unitExcludes :: [Branch], unitStack :: [StackLimit]}

-- | The bytes that the unit's own frames may take below each of the entries, retained callees not counted.
data StackLimit = StackLimit {limitEntries :: [Word32], limitBytes :: Word32}

bare :: Unit
bare = Unit {unitImage = Image4, unitCode = [], unitState = [], unitEntries = [], unitShares = [], unitGuarded = [], unitReliesOn = [], unitPointers = [], unitTables = [], unitNumbers = [], unitExcludes = [], unitStack = []}

-- | Tasks 6 and 9 with the timers, the delay and the interrupt attachment (`//replacement/time_services:in-place-image`).
timeServices :: Unit
timeServices = bare
  { unitCode = [(0x64e918, 0x64ebd0), (0x69b1a0, 0x69c77c)]
  , unitState = [(0x954de4, 0x955180), (0x95ab1c, 0x95ada0)]
  , unitEntries = [0x64e918, 0x64eb20, 0x69b1a0, 0x69b228, 0x69b328, 0x69b7a4, 0x69b9c4, 0x69bdc0, 0x69c364, 0x69c3f8, 0x69c430, 0x69c4a4, 0x69c628]
  , unitPointers = [(0xd686cc, 0x69b660)] }

-- | Task creation and its storage release (`//replacement/task_submission:task-submission-image`).
taskCreation :: Unit
taskCreation = bare {unitCode = [(0x725dd8, 0x72612c)], unitEntries = [0x725dd8, 0x726098]}

-- | The SPI ports but for their DMA part (`//replacement/serial_port:in-place-image`), over the seven functions nothing
-- calls too. The guard is KD1's branch at the FIFO acknowledge; its way back, its row in the address list and its site row
-- stay. Stock keeps the DMA part, which shares the port table, and reads the descriptor table the unit has a copy of.
serialPort :: Unit
serialPort = bare
  { unitCode = [(0x64a614, 0x64c61c), (0x64d1f0, 0x64dc00)]
  , unitEntries = [0x64a65c, 0x64bd1c, 0x64bf40, 0x64c1cc, 0x64c4e0, 0x64d1f0, 0x64d29c]
  , unitGuarded = [Change 0x64c5e0 0xe1833001 0xea128bd3]
  , unitReliesOn = [(0x64c61c, 0x64d1f0), (0x7c884c, 0x7c8a44)]
  , unitPointers = [(0xaef5dc, 0x64c5e4), (0xaf047c, 0x64c5e0), (0xaf09c4, 0x64c5e0), (0x8110c8, 0x64bff0)] }

-- | The keys, dials and shutter button (`//replacement/input_driver:in-place-image`). The unit relies on stock's power
-- interrupt handler and its attach, which set the power word's countdown, on the tables of handlers and keys with the two
-- triplet pointers it has no code for, and on the table of interrupt pads. The two pointers are 16-bit samples in two
-- copies of one table.
input :: Unit
input = bare
  { unitCode = [(0x6a03f0, 0x6a1b40), (0x6a1c50, 0x6a299c), (0x6a2d00, 0x6a3698), (0x6a3b4c, 0x6a3f1c), (0x6a406c, 0x6a4310)]
  , unitState = [(0x91a6bc, 0x91a760), (0x91690c, 0x917c10)]
  , unitEntries = [ 0x6a0bb0, 0x6a0cc4, 0x6a0d00, 0x6a0d40, 0x6a1ad0, 0x6a1c50, 0x6a1e5c, 0x6a27a8, 0x6a282c, 0x6a2d00, 0x6a2f44, 0x6a2f58, 0x6a2f6c, 0x6a2f80
                  , 0x6a2f94, 0x6a33f0, 0x6a3b4c, 0x6a406c ]
  , unitReliesOn = [(0x6a00a8, 0x6a01c0), (0x7c9124, 0x7c94f0), (0x82809c, 0x828510)]
  , unitPointers = [(0x7e6b74, 0x6a113c), (0x80ca54, 0x6a113c), (0x7dd6c8, 0x6a2e54)] }

-- | The clock levels, gates and AV clock (`//replacement/clocks:in-place-image`). The pointer is a word of noise. The wait
-- for the AV clock masks core 0 and holds the cross-core lock for up to 100 ms, which core 1's fault path does not allow.
clocks :: Unit
clocks = bare
  { unitCode = [(0x649624, 0x64a614)]
  , unitState = [(0x409c1e30, 0x409c2644)]
  , unitEntries = [0x649624, 0x64982c, 0x649988, 0x6499d0, 0x649ab0, 0x649c4c, 0x649ddc, 0x64a010]
  , unitPointers = [(0x10dcbac, 0x649fa8), (0x1089828, 0x9c25b1)]
  , unitExcludes =
      [ Branch 0xb2ac58 faultPath "switches the camera off after 50 ms without a tick of core 0"
      , Branch 0xb2a0e0 faultPath "switches the camera off after 60 ms of core 1's wait for a lock" ]
  , unitStack = [] }
  where faultPath = (0xb35800, 0xb35900)

-- | The ADC's start and its reader (`//replacement/adc:in-place-image`). The pointer is a word of a table of numbers.
adc :: Unit
adc = bare
  { unitCode = [(0x649070, 0x649624)]
  , unitState = [(0x943248, 0x943250)]
  , unitEntries = [0x649070, 0x6490dc, 0x6495b8]
  , unitPointers = [(0x7a1fd0, 0x649393)] }

-- | The companion chip, the date from its counter, and the pads' start and release (`//replacement/clock_chip:in-place-image`).
-- The word at @0x6a59b8@ is the persistence guard's branch, which comes back to the next. The pointers are the return
-- addresses its two lists of admitted writes name.
clockChip :: Unit
clockChip = bare
  { unitCode = [(0x656788, 0x656a34), (0x6a5634, 0x6a59b8), (0x6a59bc, 0x6a6124)]
  , unitState = [(0x89f814, 0x89f830)]
  , unitShares = [0x89f824, 0x89f828, 0x89f82c] -- the start status for the journal, and the bus's completion flags
  , unitEntries = [ 0x656788, 0x6568ec, 0x6a5634, 0x6a564c, 0x6a5664, 0x6a567c, 0x6a5694, 0x6a56ac, 0x6a56dc, 0x6a570c, 0x6a5724, 0x6a5920, 0x6a59bc, 0x6a5be8
                  , 0x6a5c08, 0x6a5ce8, 0x6a5ed0, 0x6a5ff0, 0x6a602c, 0x6a6050, 0x6a6074, 0x6a60b4 ]
  , unitPointers = [(0xaf049c, 0x6a5c90), (0xaf04ac, 0x6a5b34), (0xaf0e5c, 0x6a5c90), (0xaf0e6c, 0x6a5b34), (0xaf0f1c, 0x6a5c00)] }

-- | The status lamp and the front light (`//replacement/lamps:in-place-image`). The pointers are stock's tables of lights and
-- of timer handlers, which only the retired code reads.
lamps :: Unit
lamps = bare
  { unitCode = [(0x69c77c, 0x69c9f8), (0x6a4660, 0x6a5634)]
  , unitState = [(0x916560, 0x9165b0)]
  , unitEntries = [0x6a4c20, 0x6a4c94, 0x6a4d84, 0x6a561c]
  , unitPointers = [(0x7c96e8 + 56 * row + 8, 0x69c77c) | row <- [0, 2, 3, 4, 5, 6, 7, 9, 10, 11, 13]]
      ++ zip [0x828538, 0x82853c ..] [0x6a4a8c, 0x6a4a70, 0x6a4a54, 0x6a4a38, 0x6a4a1c, 0x6a4a1c]
      ++ [(0x10a0740, 0x6a4c90), (0x10a2c9c, 0x6a55c4)] }

-- | The television's driver and the forwarders that alone call it (`//replacement/hdmi:in-place-image`). The pointers are
-- stock's table of its messages and states, which only the retired task reads, two texts and
-- a word of a table of numbers.
television :: Unit
television = bare
  { unitCode = [(0x6ce82c, 0x6ce8f0), (0x6d4834, 0x6d6e70)]
  , unitState = [(0x93a760, 0x93a80c)]
  , unitEntries = [0x6ce82c, 0x6ce84c, 0x6ce860, 0x6ce870, 0x6ce8a0, 0x6ce8b0]
  , unitPointers =
      [ (0xe540b4, 0x6d6300), (0xe540cc, 0x6d6200)
      , (0x1385588, 0x6d6574), (0x7aa008, 0x6d6000), (0x1097330, 0x6d6bb0), (0x109a6a8, 0x6d6a4c) ]
      ++ [ (0x7cfb14, 0x6d6c88), (0x7cfb38, 0x6d5b6c), (0x7cfb5c, 0x6d60c8), (0x7cfb60, 0x6d60a8), (0x7cfb64, 0x6d6088), (0x7cfb68, 0x6d605c)
        , (0x7cfb6c, 0x6d6030), (0x7cfb70, 0x6d6004), (0x7cfb74, 0x6d5ff4), (0x7cfb78, 0x6d6c10), (0x7cfb84, 0x6d5f18), (0x7cfb88, 0x6d6818)
        , (0x7cfb8c, 0x6d4a60), (0x7cfb94, 0x6d658c), (0x7cfb98, 0x6d6b50), (0x7cfbb4, 0x6d5e44), (0x7cfbe4, 0x6d69e0) ] }

-- | The camera's clock with its task (`//replacement/calendar:in-place-image`).
calendar :: Unit
calendar = bare
  { unitCode = [(0x69d2e8, 0x69da38), (0x6b0e74, 0x6b21e0)]
  , unitState = [(0x409c3498, 0x409c34cc)]
  , unitEntries = [0x69d2e8, 0x69d2f8, 0x69d308, 0x69d318, 0x69d328, 0x69d338, 0x69d348, 0x69d358, 0x69d384, 0x69d534, 0x69d56c, 0x69d894, 0x6b2014] }

-- | The sounds of keys and other operations (`//replacement/key_sounds:in-place-image`), with the only sender of their
-- message, which nothing else calls.
keySounds :: Unit
keySounds = bare {unitCode = [(0x6e62a0, 0x6e62dc), (0x6eaf90, 0x6eaff0)], unitEntries = [0x6e62a0]}

-- | Answers over stock's sound code (`//replacement/silent_sound:in-place-image`), without the spans of `keySounds`. The
-- tables name the retired code, and only it reads them. The pointers are three words of noise, a callback in a request the
-- retired code copies, and data that reads as branches.
silentSound :: Unit
silentSound = bare
  { unitCode = [(0x6e4a7c, 0x6e62a0), (0x6e62dc, 0x6ea4cc), (0x6ea514, 0x6eaf90), (0x6eaff0, 0x6ed350)]
  , unitState = [(0x9566b0, 0x956750)]
  , unitEntries = [ 0x6e4ab4, 0x6e4bb8, 0x6e4be4, 0x6e4c10, 0x6e4c64, 0x6e4c84, 0x6e4c94, 0x6e4cc8, 0x6e5094, 0x6e6210, 0x6e7858, 0x6eb0f4, 0x6ec520, 0x6ec538
                  , 0x6ec554, 0x6ec570, 0x6ec630, 0x6ec694, 0x6ec6c8, 0x6ecedc, 0x6ed00c, 0x6ed0d8, 0x6ed150, 0x6ed208 ]
  , unitTables = [(0x7d13f0, 0x7d2170), (0x8291c0, 0x8297e4)]
  , unitPointers =
      [ (0x8973f4, 0x6e4e44), (0x1448504, 0x6e6564), (0x7d08ac, 0x6e50ac), (0x10996dc, 0x6e4f1c), (0x1098340, 0x6e5384), (0x7a79b0, 0x6e7994)
      , (0x10210e4, 0x6e7c54), (0x1021324, 0x6e8294), (0x109b038, 0x6e8f70), (0x1094c64, 0x6ea8f4), (0x10bf418, 0x6eb4a8), (0xe48838, 0x6ebe00)
      -- The wireless chip's image, `[0x12b2cb0, 0x12d4274)`.
      , (0x12b9bb0, 0x6eb128), (0x12c5890, 0x6e7244), (0x12c7f68, 0x6e7148)
      -- The texts "pin" and "ton".
      , (0x131e898, 0x6e6970), (0x131ea48, 0x6e6f74), (0x13656e8, 0x6e6f74), (0x1365728, 0x6e6f74) ] }

-- | The search for faces with its task (`//replacement/face_search:in-place-image`). The tables of the block at `0x106f3e8` and
-- `0x1070408` stay, and so do the constructor at `0x1066280` and the task's name at `0x1066474`. The addresses in `unitTables` are the
-- retired driver's; the pointers are text, fonts, pictures and Thumb instructions of the Root that read as branches or addresses.
-- The Root calls the list and the reset past stock's entries, at `0x106a2f0` and `0x106d02c`.
faceSearch :: Unit
faceSearch = bare
  { unitImage = Image5
  , unitCode = [(0x1064850, 0x1065740), (0x1066230, 0x1066280), (0x106631c, 0x1066474), (0x106647c, 0x106f3e8), (0x1070808, 0x10713e4)]
  , unitState = [(0x14d85f0, 0x14daa48)]
  , unitEntries = [0x106631c, 0x106635c, 0x106636c, 0x106637c, 0x106638c, 0x106639c, 0x10663d0, 0x10663e0, 0x1066418, 0x106a2f0, 0x106ceec, 0x106d02c]
  , unitTables = [(0x10713e4, 0x10713f4)]
  , unitPointers =
      [ (0x84821c, 0x1064fec), (0x854b84, 0x106ed5c), (0x854bbc, 0x106dd7c), (0x854bf8, 0x106d1d0), (0x1020f00, 0x1067708)
      , (0x1021138, 0x1067d40), (0x1062008, 0x1068c0c), (0x109af94, 0x1069d48), (0x109f36c, 0x106ab18), (0x10a2bd4, 0x1065734)
      , (0x10a3728, 0x106df3c), (0x10a5564, 0x106793c), (0x10cd510, 0x106abb0), (0x10d4fcc, 0x106e680)
      , (0xb57ac8, 0x1069364), (0xb67238, 0x106a590), (0xb68834, 0x1066fe8), (0xbc6868, 0x106f108) ] }

-- | Task 34, the panel (`//replacement/panel_task:in-place-image`), around the register write at `0x6d3e64`. Stock's step
-- tables stay and nothing reads them any more.
panelTask :: Unit
panelTask = bare
  { unitCode = [(0x6d28a8, 0x6d3e64), (0x6d3f38, 0x6d4834)]
  , unitEntries = [0x6d28a8, 0x6d293c, 0x6d29bc, 0x6d29ec, 0x6d2a1c, 0x6d2abc, 0x6d2ae8, 0x6d2b18, 0x6d2b90, 0x6d2bbc, 0x6d2bec, 0x6d2d80
                  , 0x6d2de0, 0x6d2df0, 0x6d2e00, 0x6d2e10, 0x6d2e24, 0x6d2ee0, 0x6d2f04, 0x6d2f28, 0x6d2fc0, 0x6d2fd0]
  , unitPointers =
      [ (0x7cf25c, 0x6d3790), (0x7cf268, 0x6d377c), (0x7cf274, 0x6d3768), (0x7cf280, 0x6d3754), (0x7cf28c, 0x6d3740)
      , (0x7cf298, 0x6d372c), (0x7cf2a4, 0x6d3718), (0x7cf2b0, 0x6d3704), (0x7cf2bc, 0x6d36f0), (0x7cf2c8, 0x6d36dc)
      , (0x7cf2d4, 0x6d36c8), (0x7cf2e0, 0x6d36b4), (0x7cf2ec, 0x6d36a0), (0x7cf2f8, 0x6d368c), (0x7cf304, 0x6d38e8)
      , (0x7cf310, 0x6d3954), (0x7cf31c, 0x6d38e8), (0x7cf328, 0x6d4700), (0x7cf33c, 0x6d3940), (0x7cf348, 0x6d3a2c)
      , (0x7cf360, 0x6d3a84), (0x7cf36c, 0x6d3a40), (0x7cf378, 0x6d3a18), (0x7cf384, 0x6d392c), (0x7cf390, 0x6d38e8)
      , (0x7cf39c, 0x6d3954), (0x7cf3a8, 0x6d38e8), (0x7cf3b4, 0x6d4700), (0x7cf3c0, 0x6d38e8), (0x7cf3cc, 0x6d467c)
      , (0x7cf3d8, 0x6d38e8), (0x7cf3e4, 0x6d3c50), (0x7cf438, 0x6d399c), (0x7cf444, 0x6d3904), (0x7cf450, 0x6d37a4)
      , (0x7cf45c, 0x6d37b8), (0x7cf468, 0x6d3918), (0x7cf480, 0x6d39dc) ] }

-- | The image input block and Task 47's routes over it (`//replacement/image_input:in-place-image`). The pointers are pairs of 16-bit numbers, three-byte
-- numbers at 0xbda7c0 and Thumb code at 0xba0348. The last ones here and in the next five units are data and Thumb code that read as
-- branches.
imageInput :: Unit
imageInput = bare
  { unitCode = [(0x65df68, 0x665224), (0xef077c, 0xef0854), (0xef0874, 0xef12f0), (0xef1b3c, 0xef2150)]
  , unitState = [(0x9431f8, 0x943248), (0x169c00c, 0x169c040)]
  , unitEntries = [ 0x65df68, 0x65e0c8, 0x65e1c4, 0x65e2c4, 0x65f0c8, 0x65f3d8, 0x65f51c, 0x65f7a4, 0x65f9c8, 0x65fbf4, 0x65fcb4, 0x65fd70, 0x660040, 0x66026c
                  , 0x66032c, 0x66049c, 0x661f3c, 0x662030, 0x6621a4, 0x662748, 0x662b60, 0x662e48, 0x662f10, 0x662fcc, 0x663040, 0x663204, 0x66382c, 0x663ad0
                  , 0x663cdc, 0x663d38, 0x6644c8, 0x664c28, 0x664c80, 0x664cd8, 0x664e14, 0x664ea8, 0x665088, 0x6651a4, 0x6651c8, 0xef0874, 0xef0890, 0xef08f0
                  , 0xef0910, 0xef0930, 0xef09dc, 0xef0a44, 0xef0aac, 0xef0ba0, 0xef0cbc, 0xef0e20, 0xef0f8c, 0xef1014, 0xef10c0, 0xef10f0, 0xef116c, 0xef12ac
                  , 0xef1b3c, 0xef1c44, 0xef1cd8, 0xef1e68, 0xef1f94, 0xef20b4, 0xef2114 ]
  , unitNumbers = [0x663b00]
  , unitPointers =
      [ (0x7d6a60, 0x660044), (0x7df3fc, 0x660074), (0x7e5120, 0x660068), (0x7e9e18, 0x660074), (0x812a94, 0x660034)
                   , (0xef6c3c, 0x661320), (0xf56514, 0x660064), (0x1009d78, 0x660064), (0x1183870, 0x66005c), (0x12c6d34, 0x6643d4)
      , (0x101f1c8, 0x661d30), (0x10954e8, 0x65fd88), (0x1096698, 0x65fb4c), (0x1097054, 0x66291c), (0x10ba434, 0x66266c), (0x10d09ec, 0x662bc4), (0x12bf1e8, 0x662c18), (0x12cb3a8, 0x65ebc0), (0x12cfaec, 0x65ee34) ]
  -- Half of what the emulator's stock left unused in a RAW shot: 492 bytes of the first task's stack, which runs the start-up,
  -- and 1,276 of Task 47's. Task 48 left 2,092, and the interrupt stack ends 3,444 below the deepest call of the unit.
  , unitStack = [StackLimit [0x662e48] 246, StackLimit [at | at <- unitEntries imageInput, at /= 0x662e48] 638] }

-- | The statistics block (`//replacement/image_statistics:in-place-image`). Root drives this block and the next two as well, so
-- their session records stay stock's. The pointers are the text "peg". The stacks are `imageInput`'s: the first task runs the
-- start-up, Task 47 the rest.
imageStatistics :: Unit
imageStatistics = bare
  { unitCode = [(0x676054, 0x67c3e0)]
  , unitState = [(0x956690, 0x9566ac)]
  , unitEntries = [ 0x676054, 0x676104, 0x676254, 0x676344, 0x67647c, 0x6768f8, 0x676c18, 0x677014, 0x6771b0, 0x6774cc, 0x677698, 0x6777a4, 0x677888, 0x6783b0
                  , 0x678754, 0x6788e8, 0x6789b4, 0x678dc4, 0x678f60, 0x6792b4, 0x679490, 0x6798a0, 0x679a3c, 0x679c60, 0x679eac, 0x679fb0, 0x67a26c, 0x67a384
                  , 0x67a640, 0x67a80c, 0x67a930, 0x67aa54, 0x67ab78, 0x67ac9c, 0x67adc0, 0x67aee4, 0x67b08c, 0x67b194, 0x67b3ec, 0x67b510, 0x67b634, 0x67b73c
                  , 0x67b800, 0x67b878, 0x67ba44, 0x67bfdc ]
  , unitPointers =
      [ (0xe49994, 0x676570), (0xe49aac, 0x676570)
      , (0x7baa00, 0x67aa08), (0x10d1628, 0x67a880), (0x12cca94, 0x677780) ]
  , unitStack = [StackLimit [0x676054] 246, StackLimit [at | at <- unitEntries imageStatistics, at /= 0x676054] 638] }

-- | The level block (`//replacement/image_levels:in-place-image`). The pointers are the text "tch". The stack is `imageInput`'s for Task 47.
imageLevels :: Unit
imageLevels = bare
  { unitCode = [(0x684eb4, 0x688e7c)]
  , unitEntries = [ 0x684eb4, 0x685004, 0x685100, 0x685208, 0x6852ec, 0x6853d0, 0x6854b4, 0x685598, 0x6856cc, 0x68577c, 0x6858e0, 0x685a84, 0x685b94, 0x685dd0
                  , 0x68604c, 0x686308, 0x686560, 0x68661c, 0x6866d4, 0x686904, 0x686b54, 0x686e10, 0x6873b8, 0x687474, 0x68752c, 0x6879a8, 0x687ef0, 0x687fc8
                  , 0x688098, 0x6882f4, 0x688730, 0x6889f0, 0x688c44 ]
  , unitPointers =
      [ (0x781e14, 0x686374), (0x13cdf68, 0x686374), (0x13ce05c, 0x686374), (0x13ce24c, 0x686374)
      , (0x108e530, 0x6868a8) ]
  , unitStack = [StackLimit (unitEntries imageLevels) 638] }

-- | The output channels' block (`//replacement/image_outputs:in-place-image`). The pointer is one of the three-byte numbers
-- `imageInput` has too. The stack is its limit for Task 47 and the interrupts.
imageOutputs :: Unit
imageOutputs = bare
  { unitCode = [(0x671aa8, 0x6742cc)]
  , unitState = [(0x95ca48, 0x95ca68)]
  , unitEntries = [ 0x671aa8, 0x671bf8, 0x671cc0, 0x671e50, 0x671eec, 0x672044, 0x6720d8, 0x6721e8, 0x6722ec, 0x6724a8, 0x6725e0, 0x67266c, 0x672830, 0x672a50
                  , 0x672b2c, 0x672c84, 0x672fcc, 0x6730b4, 0x6732f0, 0x6734d4, 0x6736b4, 0x67395c, 0x673a6c, 0x673af8, 0x673b90, 0x673c28, 0x673db8, 0x673f1c
                  , 0x674254, 0x674290 ]
  , unitNumbers = [0x673c00]
  , unitPointers =
      [ (0x7aa9f8, 0x6742ac), (0x7e2338, 0x673a08), (0x12c6e80, 0x673778) ]
  , unitStack = [StackLimit (unitEntries imageOutputs) 638] }

-- | The parameter registers (`//replacement/image_parameters:in-place-image`), with the bodies of stock's that only its own ones
-- call. The pointers are a word of a table of numbers and the instruction `rsbeq r4, r9, r4`. The stack is `imageInput`'s for
-- Task 47.
imageParameters :: Unit
imageParameters = bare
  { unitCode = [(0x6913a8, 0x693c94), (0x693df8, 0x6942e4), (0xd5d268, 0xd5d294), (0xd5dfd4, 0xd5dfec), (0xd5e1b8, 0xd5e564), (0xda21cc, 0xda24b4)]
  , unitEntries = [ 0x6913a8, 0x69191c, 0x691e28, 0x691f74, 0x692190, 0x6923d0, 0x6926e0, 0x692a88, 0x692b8c, 0x692ce8, 0x692e14, 0x69322c, 0x693390, 0x6934dc
                  , 0x693aec, 0xd5d268, 0xd5d27c, 0xd5dfd4, 0xd5e1b8, 0xd5e1d4, 0xd5e1f4, 0xd5e208, 0xd5e240, 0xd5e258, 0xd5e284, 0xd5e2d4, 0xd5e310, 0xd5e33c
                  , 0xd5e368, 0xd5e394, 0xd5e3c0, 0xd5e3ec, 0xd5e418, 0xd5e444, 0xd5e474, 0xd5e4a0, 0xd5e50c, 0xd5e538 ]
  , unitPointers =
      [ (0x10896d4, 0x692f14), (0x13ffad0, 0x694004)
      , (0x108f25c, 0x691d48), (0x10a6368, 0xd5e36c), (0x12c4084, 0x691eec), (0x12d309c, 0x691970) ]
  , unitStack = [StackLimit (unitEntries imageParameters) 638] }

-- | The block at @0xfff11000@ (`//replacement/image_page_11:in-place-image`), with stock's setters that only its bodies call.
imagePage11 :: Unit
imagePage11 = bare
  { unitCode = [(0x6707a0, 0x670810), (0x670860, 0x671118), (0x671204, 0x671300), (0x671450, 0x6717d0), (0x671934, 0x671994), (0x6719e0, 0x671aa8), (0xee8e88, 0xee92e4)]
  , unitState = [(0x169b3b4, 0x169b3f4)]
  , unitEntries = [0xee8e88, 0xee8eb8, 0xee9248, 0xee9280, 0xee92d0]
  , unitPointers = [(0x12b5138, 0x671080), (0x12c7d78, 0xee9124)]
  , unitStack = [StackLimit (unitEntries imagePage11) 638] }

-- | The sensor's clocks (`//replacement/image_sensor_clocks:in-place-image`), which Tasks 6 and 47 switch.
imageSensorClocks :: Unit
imageSensorClocks = bare
  { unitImage = Image5, unitCode = [(0xef3130, 0xef3350)]
  , unitState = [(0x169c1cc, 0x169c1d0)]
  , unitEntries = [0xef3130, 0xef320c, 0xef3234, 0xef325c] }

-- | The sensor's supply (`//replacement/image_sensor_supply:in-place-image`), in the room of a function that nothing calls or
-- names too. The pointers are words of tables of numbers.
imageSensorSupply :: Unit
imageSensorSupply = bare
  { unitCode = [(0x67c648, 0x67cd7c), (0x1002dbc, 0x10032cc)]
  , unitEntries = [0x1003020, 0x1003040, 0x100312c]
  , unitNumbers = [0x1002e00, 0x1002f00, 0x1003000, 0x1003100, 0x1003200]
  , unitPointers = [(0xe40e14, 0x1003054), (0xe40e34, 0x1003014)] }

-- | The converter that live view's scene recognition and the development share (`//replacement/window_converter:in-place-image`).
-- The pointers are a word of packed data, a number in a table, and a word of the Root image's Thumb code.
windowConverter :: Unit
windowConverter = bare
  { unitCode = [(0x681478, 0x683824), (0xda5edc, 0xda61d8)]
  , unitEntries = [0xda5edc, 0xda5f14, 0xda5f24, 0xda5f34, 0xda5f4c, 0xda5f5c, 0xda5f88, 0xda608c, 0xda6158, 0xda6184]
  , unitPointers = [(0x12bde80, 0x68160c), (0x12d4e80, 0x681590)] }

-- | Development's register drivers (`//replacement/development_drivers:in-place-image`). The pointers are words of the Root image's
-- Thumb code that read as branches, and words of stock's and of owned data.
developmentDrivers :: Unit
developmentDrivers = bare
  { unitCode = [(0x6748a8, 0x67566c), (0x6757c8, 0x675ff8), (0x688f58, 0x68b674), (0x68b750, 0x68bf44), (0x68ecf8, 0x68edb0), (0x68f5b0, 0x68f668)]
  , unitEntries =
      [ 0x6748a8, 0x674978, 0x674a4c, 0x674d8c, 0x6750c4, 0x6757c8, 0x675cbc, 0x675cf0, 0x688f58, 0x688ff0, 0x689048, 0x6890a0
      , 0x6890f8, 0x689150, 0x6891c8, 0x689240, 0x689298, 0x6893f4, 0x68949c, 0x689604, 0x6899fc, 0x689fe8, 0x68ae24, 0x68b750
      , 0x68b7a8, 0x68b800, 0x68b858, 0x68bab0, 0x68bd4c, 0x68be84, 0x68ecf8, 0x68f5b0 ]
  , unitPointers = [ (0x1092f28, 0x689688), (0x12b68d4, 0x68a738)
      ] }

-- | The pulse unit's and the periodic timers' drivers (`//replacement/timer_channels:in-place-image`). The pointers are pairs of
-- numbers and texts in stock's tables, and words of the Root image's Thumb code.
timerChannels :: Unit
timerChannels = bare
  { unitCode = [(0x64fbc4, 0x651400), (0x652b90, 0x652ce0), (0x654cc4, 0x655084), (0x655b28, 0x656788)]
  , unitState = [(0x94446c, 0x9444cc), (0x955a00, 0x955ac4)]
  , unitEntries =
      [ 0x64fbc4, 0x64fcc0, 0x64fd68, 0x650738, 0x652b90, 0x654cc4, 0x655b28, 0x655c24, 0x655ccc, 0x655fe8, 0x656128, 0x656178
      , 0x6561c8, 0x656218 ]
  , unitPointers =
      [ (0x7b5e98, 0x650000), (0x7d5d84, 0x64ff88), (0x7dd718, 0x64ffa8), (0x7e014c, 0x64ff38), (0x7e2c64, 0x64ffe8), (0x7e8134, 0x64ffa8)
      , (0x7eab68, 0x64ff38), (0x812a50, 0x64ff60), (0xb7fbe4, 0x650c30), (0xb801a8, 0x6511f4), (0xd69170, 0x650064), (0xf595d0, 0x650540)
      , (0xf595d4, 0x650548), (0xf595d8, 0x65054c), (0xf595dc, 0x650550), (0xf595e0, 0x650554), (0xf5a43c, 0x650fac), (0xf5a440, 0x6513b4)
      , (0xf5a444, 0x6513b8), (0xf5a448, 0x6513bc), (0xfe6970, 0x650064), (0x12c5efc, 0x650418), (0x14285d0, 0x650004) ] }
-- | Task 40, the output modes (`//replacement/output_task:in-place-image`). Stock's step tables stay and nothing reads them
-- any more. The word at `0x1096814` is data that only reads as a branch.
outputTask :: Unit
outputTask = bare
  { unitCode = [(0x6d1b3c, 0x6d28a8)]
  , unitEntries = [0x6d202c, 0x6d2088, 0x6d20a4, 0x6d20dc, 0x6d20fc, 0x6d2230, 0x6d22b8, 0x6d22f0, 0x6d23bc, 0x6d23f0]
  , unitPointers =
      [ (0x7cf140, 0x6d2548), (0x7cf14c, 0x6d24b0), (0x7cf164, 0x6d260c), (0x7cf170, 0x6d25f0), (0x7cf17c, 0x6d25c8)
      , (0x7cf188, 0x6d25a0), (0x7cf194, 0x6d2564), (0x7cf1a0, 0x6d2580), (0x7cf1ac, 0x6d24b0), (0x7cf1c4, 0x6d260c)
      , (0x7cf1d0, 0x6d25f0), (0x7cf1dc, 0x6d25c8), (0x7cf1e8, 0x6d25a0), (0x7cf1f4, 0x6d2564), (0x7cf200, 0x6d2580)
      , (0x7cf20c, 0x6d2548), (0x7cf218, 0x6d24b0), (0x7cf230, 0x6d2508), (0x7cf23c, 0x6d24e8), (0x7cf248, 0x6d24b0) ] }

-- | Image 6's areas (`//replacement/loaded_areas:in-place-image`): Task 95 with its queue and calls, the two abort entries
-- that let a task wait for an area, and the loader's step for image 6. The body of that step, `[0x6a9854, 0x6a9938)`, is the
-- SD start's own and stays without a caller; it names the trap at `0x73b924`.
loadedAreas :: Unit
loadedAreas = bare
  { unitCode = [(0x61c700, 0x61c8cc), (0x6a9844, 0x6a9854), (0x73b760, 0x73c0d4)]
  , unitEntries = [0x6a9844, 0x73b7a0, 0x73b834, 0x73b924, 0x73bf64]
  , unitGuarded = -- the SD start's
      [ Change 0x6a9844 0xe92d48f0 0xe92d4800, Change 0x6a9848 0xe28db014 0xeb000001, Change 0x6a984c 0xe24dd008 0xe28fe0d8
      , Change 0x6a9850 0xe3a00006 0xe8bd8800 ] }

-- | The message, handle and delay wrappers (`//replacement/startup_services:wrappers-image`).
kernelWrappers :: Unit
kernelWrappers = bare
  { unitCode = [(0x65722c, 0x6574b4), (0x723ffc, 0x7240c8), (0x72503c, 0x725214), (0x725318, 0x725424)]
  , unitEntries = [0x65722c, 0x657384, 0x65744c, 0x723ffc, 0x72503c, 0x725318]
  , unitPointers = [(0xdad714, 0x657270), (0x69ce78, 0x657300)] -- the text "pre", and stock's start-up, which `startUp` replaces
  }

-- | The start-up phases and the kernel install (`//replacement/startup_services:start-image`), with the space the
-- wrappers leave free.
startUp :: Unit
startUp = bare {unitCode = [wrapperSpace, (0x69cdf8, 0x69cf84), (0x725a04, 0x725b54)], unitEntries = [0x69cdf8]}

-- | Message 0x3c0c (`//replacement/calculation_messages:flicker-image`).
flickerDetector :: Unit
flickerDetector = bare {unitImage = Image5, unitCode = [(0xf7e624, 0xf7fb04)], unitEntries = [0xf7f104, 0xf7f114]}

-- | Message 0x3d00 (`//replacement/frame_measurement:measurement-image`).
frameMeasurement :: Unit
frameMeasurement = bare {unitImage = Image5, unitCode = [(0xf7448c, 0xf76414)], unitEntries = [0xf7448c]}

-- | Message 0x3d01 (`//replacement/frame_measurement:evaluation-image`).
frameEvaluation :: Unit
frameEvaluation = bare {unitImage = Image5, unitCode = [(0xf7aa88, 0xf7e364)], unitEntries = [0xf7aa88]
  , unitPointers = [(0x109b13c, 0xf7cb38)] }

-- | Message 0x3d02 (`//replacement/frame_measurement:balance-image`).
frameBalance :: Unit
frameBalance = bare {unitImage = Image5, unitCode = [(0xfe6cdc, 0xfe7300)], unitEntries = [0xfe6cdc]}

-- | Message 0x3c00 (`//replacement/exposure_messages:evaluation-image`).
exposureEvaluation :: Unit
exposureEvaluation = bare {unitImage = Image5, unitCode = [(0xf496b0, 0xf496d4), (0xf627d0, 0xf635dc)], unitEntries = [0xf496b0]}

-- | Message 0x3c11 (`//replacement/exposure_messages:light-image`).
exposureLight :: Unit
exposureLight = bare {unitImage = Image5, unitCode = [(0xf49614, 0xf49668), (0xfe765c, 0xfe7f3c)], unitEntries = [0xf49614]}

-- | Message 0x3c0f (`//replacement/exposure_messages:white-balance-image`).
whiteBalance :: Unit
whiteBalance = bare {unitImage = Image5, unitCode = [(0xf49728, 0xf4977c), (0xfe7300, 0xfe765c)], unitEntries = [0xf49728]}

-- | Message 0x3c01 (`//replacement/exposure_messages:correction-image`). Message 0x3d01 calls its other entries.
exposureCorrection :: Unit
exposureCorrection = bare
  { unitImage = Image5
  , unitCode = [(0xf4968c, 0xf496b0), (0xf53424, 0xf5387c), (0xf538d4, 0xf53c60), (0xf53d90, 0xf54570), (0xf54910, 0xf56280), (0xf5ed38, 0xf5f2d8), (0xf61e00, 0xf624a8), (0xf635dc, 0xf643a4)]
  , unitEntries = [0xf4968c, 0xf53850, 0xf539ac, 0xf53a50, 0xf53d90, 0xf54910, 0xf549d8, 0xf54c2c, 0xf54f0c, 0xf5553c, 0xf557f0, 0xf55aec, 0xf55e98, 0xf560a0, 0xf561e0, 0xf5ed38, 0xf5ee68, 0xf61e00, 0xf61fa0, 0xf620a8]
  }

-- | Message 0x3c10 (`//replacement/exposure_messages:shot-balance-image`). Message 0x3d02 and `0xfe170c` call its other entries.
shotBalance :: Unit
shotBalance = bare
  { unitImage = Image5
  , unitCode = [(0xf496d4, 0xf49728), (0xfde2dc, 0xfde63c), (0xfde670, 0xfe044c), (0xfe04c4, 0xfe0694), (0xfe07ec, 0xfe170c), (0xfe1a1c, 0xfe3cbc), (0xfe3d70, 0xfe68dc), (0xfe6b3c, 0xfe6cdc)]
  , unitEntries = [0xf496d4, 0xfe0020, 0xfe07ec, 0xfe085c, 0xfe0ccc, 0xfe4304, 0xfe4340, 0xfe4988, 0xfe4bd4, 0xfe4ea4, 0xfe52c0, 0xfe53d0, 0xfe54cc, 0xfe5648, 0xfe5c20, 0xfe65b0]
  -- values of two registers, and noise tables
  , unitPointers = [(0x7aee58, 0xfe0000), (0x7afe48, 0xfe0000), (0x7dd69c, 0xfdfc08), (0x7e80b8, 0xfdfc08), (0x109edf8, 0xfe07fc), (0x10a53d0, 0xfdf804), (0x10a54b8, 0xfe0404)]
  }

-- | Message 0x3c02 (`//replacement/exposure_messages:targets-image`). Message 0x3d01, `0xf73fc0` and `0xf7a4c8` call its other
-- entries.
shotTargets :: Unit
shotTargets = bare
  { unitImage = Image5
  , unitCode = [(0xf49668, 0xf4968c), (0xf5f5bc, 0xf5f5d4), (0xf5f734, 0xf5f9fc), (0xf60198, 0xf601fc), (0xf66080, 0xf68b14), (0xf788dc, 0xf78980), (0xf79178, 0xf792e4), (0xf7948c, 0xf797f0), (0xf79a6c, 0xf79b94), (0xf79e48, 0xf7a0cc)]
  , unitEntries = [0xf49668, 0xf5f734, 0xf5f86c, 0xf66e3c, 0xf788dc, 0xf79178, 0xf79a6c, 0xf79e48]
  }

-- | Message 0x3c0e (`//replacement/calculation_messages:floor-image`).
captureFloor :: Unit
captureFloor = bare {unitImage = Image5, unitCode = [(0xf4977c, 0xf497d0), (0xfb1ee4, 0xfb236c)], unitEntries = [0xf4977c]}

-- | Each loader's kernel log and mailbox services (`//replacement/loader_services`).
loaderServicesA, loaderServicesB :: Unit
loaderServicesA = bare
  { unitImage = LoaderA, unitCode = [(0x41320, 0x42420), (0x4aa44, 0x4b38c), (0x4d5bc, 0x4d6c4)]
  , unitEntries = [ 0x41354, 0x41548, 0x415a0, 0x41668, 0x41a34, 0x41c8c, 0x41f70, 0x4208c, 0x42188, 0x422d8, 0x423d4, 0x423f4
                  , 0x4aa44, 0x4ad48, 0x4af9c, 0x4b0e4, 0x4d5bc, 0x4d654 ] }
loaderServicesB = bare
  { unitImage = LoaderB, unitCode = [(0xd1320, 0xd2420), (0xdaa04, 0xdb34c), (0xdd580, 0xdd688)]
  , unitEntries = [0xd1354, 0xd15a0, 0xd1668, 0xdaa04, 0xdad08, 0xdaf5c, 0xdb0a4, 0xdd580, 0xdd618]
  , unitPointers = [(0x871e08, 0xd1e44), (0x10c88f0, 0xdab04)] } -- packed data and picture data

-- | Loader A's start, tick and fault entries (`//replacement/loader_start:loader-a`).
loaderStart :: Unit
loaderStart = bare
  { unitImage = LoaderA
  , unitCode =
      [ (0x40000, 0x40100), (0x40128, 0x40168), (0x40368, 0x40b00), (0x40b24, 0x40c8c), (0x40cac, 0x40de4), (0x424f8, 0x4252c)
      , (0x42574, 0x42588), (0x4259c, 0x425c8), (0x427b8, 0x427d4), (0x42830, 0x42a98), (0x42b00, 0x42eb0), (0x434f0, 0x43550)
      , (0x43810, 0x439d8), (0x43a3c, 0x43c48), (0x43e18, 0x43f70), (0x43f9c, 0x44018), (0x47580, 0x47604), (0x48044, 0x480cc)
      , (0x48e38, 0x48edc), (0x4a9bc, 0x4aa44), (0x4b38c, 0x4b41c), (0x4ccbc, 0x4cd24), (0x4ce38, 0x4d094), (0x4daa0, 0x4dae0) ]
  , unitEntries = [0x40020, 0x40b24, 0x40cac, 0x42574, 0x4257c, 0x427b8, 0x42840]
  , unitPointers = [(0x109589c, 0x480a8)] }

-- | Loader B's start, tick and fault entries (`//replacement/loader_start:loader-b`). Its task reset keeps its address.
peerStart :: Unit
peerStart = bare
  { unitImage = LoaderB
  , unitCode =
      [ (0xd0000, 0xd0100), (0xd0128, 0xd0168), (0xd0368, 0xd0b00), (0xd0b24, 0xd0c8c), (0xd0cac, 0xd0de4), (0xd24f8, 0xd252c)
      , (0xd2574, 0xd2588), (0xd259c, 0xd25c8), (0xd27b8, 0xd27d4), (0xd2830, 0xd2a98), (0xd2b00, 0xd2eb0), (0xd34f0, 0xd3550)
      , (0xd3810, 0xd398c), (0xd39f0, 0xd3c04), (0xd3d8c, 0xd3f2c), (0xd3f58, 0xd3fd4), (0xd7540, 0xd75c4), (0xd8004, 0xd808c)
      , (0xd8df8, 0xd8e9c), (0xda97c, 0xdaa04), (0xdb34c, 0xdb3dc), (0xdbdfc, 0xdbe44), (0xdcc7c, 0xdcce4), (0xdcdf8, 0xdd054)
      , (0xdda64, 0xddaa0) ]
  , unitEntries = [0xd0020, 0xd0b24, 0xd0cac, 0xd2574, 0xd257c, 0xd27b8, 0xd2840, 0xd3d8c]
  , unitPointers = [(0x109940c, 0xd2bd4)] }

-- | The witness's branches out of the tick handler and the fault dispatcher, which outlast the code around them.
loaderHooks :: [(Word32, Word32)]
loaderHooks = [(0x40b58, 0xea2bd328), (0x40cf4, 0xeb0029d3), (0xd0b58, 0xeafdec5c), (0xd0cf4, 0xea2964c4)]

wrapperSpace :: (Word32, Word32)
wrapperSpace = (0x657300, 0x657384)

-- | Stock from image 4's base to image 5's end, zeros between the two: the @Image4@ of a unit
-- with code in both.
withImage5 :: B.ByteString -> B.ByteString -> B.ByteString
withImage5 image4 image5 = image4 <> B.replicate (fromIntegral (0xbf1a00 - image4Base) - B.length image4) 0 <> image5

-- | The unit's stock image as its parent and its twin hold it.
data Stock = Stock {parentStock, twinStock :: B.ByteString}

-- | Image 4 under `startUp`: both images' clear ends at the bank, and `kernelWrappers` left traps in the parent.
-- Refused: a link whose clear ends elsewhere.
startStock :: E.Elf -> B.ByteString -> Either String Stock
startStock elf image4 = do
  unless (E.wordAt elf 0x69cf80 == Just imageBase) (Left "the link's clear does not end at the bank's base")
  let reserved = applyChanges image4 [Change (at - image4Base) old new | Publication _ at old new <- reservationPublications, at >= 0x69cdf8, at < 0x69cf84]
      (from, to) = wrapperSpace
      freed = [Change (at - image4Base) (wordAt image4 (at - image4Base)) bothTrap | at <- [from, from + 4 .. to - 4]]
  pure (Stock (applyChanges reserved freed) reserved)

-- | The unit's link over its extents, `bothTrap` in each byte the link leaves undefined. Refused: a section outside the
-- unit's code or state, and state with initial values.
unitPlaced :: Unit -> B.ByteString -> E.Elf -> Either String [Placed]
unitPlaced unit stockImage elf = do
  forM_ [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0] $ \s -> do
    let inside = any (\(from, to) -> E.sectionAddress s >= from && E.sectionAddress s + E.sectionSize s <= to)
        room = if E.sectionType s == 8 then unitState unit else unitCode unit
    unless (inside room) (Left ("section " ++ E.sectionName s ++ " leaves the unit's extents"))
  forM_ (unitEntries unit) $ \at -> unless (all (\i -> E.byteAt elf (at + i) /= Nothing) [0 .. 3]) (Left ("the link has no entry at " ++ hex at))
  held <- unitStock unit stockImage
  pure [ Placed from stock (B.pack [fromMaybe (byteOf bothTrap a) (E.byteAt elf a) | a <- [from .. to - 1]])
       | ((from, to), (_, stock)) <- zip (unitCode unit) held, to > from ]

-- | The entries whose own frames take more than their limit: entry and bytes. Refused: a link whose depth cannot be told.
overLimit :: Unit -> E.Elf -> Either String [(Word32, Word32)]
overLimit unit elf = concat <$> mapM limited (unitStack unit)
  where
    limited (StackLimit entries most) = filter ((> most) . snd) <$> mapM depth entries
    depth at = do
      name <- maybe (Left ("no function at the entry " ++ hex at)) (Right . E.symbolName)
        (find (\s -> E.symbolValue s == at && E.symbolKind s == E.FunctionSymbol) (E.elfSymbols elf))
      sites <- refused at (Stack.stackInventory elf inUnit Nothing name)
      -- A function a caller gave has no depth of ours.
      table <- Stack.stackTable 4 [(Stack.transferSymbol s, Stack.transferOffset s, "a caller's function", [Stack.RetainedTarget 4]) | s <- sites]
      (,) at . Stack.pathBytes <$> refused at (Stack.stackPathWithTable elf inUnit table name)
    refused at = either (\reason -> Left ("the stack below " ++ hex at ++ ": " ++ show reason)) Right
    inUnit a = any (\(from, to) -> a >= from && a < to) (unitCode unit)

-- | The unit's code as the parent holds it: stock with the guard's words.
unitStock :: Unit -> B.ByteString -> Either String [(Word32, B.ByteString)]
unitStock unit stockImage = do
  forM_ (unitGuarded unit) $ \(Change at old _) -> unless (wordAt stockImage (at - base) == old) (Left ("stock has another word at " ++ hex at))
  let guarded = applyChanges stockImage [Change (at - base) old new | Change at old new <- unitGuarded unit]
  pure [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - base)) guarded)) | (from, to) <- unitCode unit]
  where base = stockBase (unitImage unit)

-- | A link over the given words of stock, each with its old value: its spans past them, and its changes, those of the given words
-- first. The other words replace traps. Over an image that holds the link @before@, every word replaces that link's, and
-- traps fill what it alone had.
linkOverEntries :: [(Word32, Word32)] -> Maybe E.Elf -> E.Elf -> Either String ([(Word32, Word32)], B.ByteString -> Either String [Change])
linkOverEntries entries before elf = do
  bodies <- bodiesOf elf
  held <- maybe (Right (M.fromList entries)) (\old -> wordsOf old <$> bodiesOf old) before
  let placed = wordsOf elf bodies
      others = M.keys (foldr (M.delete . fst) (M.union placed held) entries)
      wordIn = M.findWithDefault bothTrap
      changes = [Change at (wordIn at held) (wordIn at placed) | at <- map fst entries ++ others]
      changesOf boot = case find (\(Change at old _) -> wordAt boot at /= old) changes of
        Just (Change at _ _) -> Left ("the parent holds other code at " ++ hex at)
        Nothing -> Right changes
  pure (bodies, changesOf)
  where
    bodiesOf link = do
      let spans = [ (low, (E.sectionAddress s + E.sectionSize s + 3) .&. 0xfffffffc)
                  | s <- E.elfSections link, E.sectionAllocated s, E.sectionSize s > 0, let low = E.sectionAddress s .&. 0xfffffffc ]
          (atEntries, bodies) = partition ((`elem` map fst entries) . fst) spans
      unless (sort (concatMap inside atEntries) == sort (map fst entries))
        (Left ("the link does not enter at stock's " ++ show (length entries) ++ " places"))
      pure bodies
    wordsOf link bodies = M.fromList [(at, fromMaybe 0 (E.wordAt link at)) | at <- map fst entries ++ concatMap inside bodies]
    inside (low, high) = [low, low + 4 .. high - 4]

-- | The unit's second link over an image that holds its first one.
unitRelinked :: Unit -> B.ByteString -> E.Elf -> E.Elf -> Either String [Placed]
unitRelinked unit image4 old new = zipWith over <$> unitPlaced unit image4 old <*> unitPlaced unit image4 new
  where over before after = after {placedStock = placedOwned before}

-- | Refused: an image that is not stock in the unit's code, but for the guard's words, and where the unit relies on it.
unitHeldStock :: Unit -> B.ByteString -> B.ByteString -> Either String ()
unitHeldStock unit stockImage boot = do
  code <- unitStock unit stockImage
  keepsStock (code ++ [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - stockBase (unitImage unit))) stockImage)) | (from, to) <- unitReliesOn unit]) boot

-- | The branches outside the unit and its @unitPointers@ to a word of its code that is not an entry: site and target.
strayBranches :: Unit -> [Link] -> B.ByteString -> [(Word32, Word32)]
strayBranches unit links boot = [(at, target) | Name at target Jump _ <- addressNames links boot, pastEntries unit at target]

-- | What the image does at a branch of @unitExcludes@: site and effect.
excluded :: Unit -> B.ByteString -> [(Word32, String)]
excluded unit boot = [(at, does) | Branch at (from, to) does <- unitExcludes unit, Just target <- [branchTarget at (wordAt boot at)], target >= from, target < to]

-- | The constants and register pairs outside a unit that name its state, past its @unitShares@ and @unitPointers@, by the
-- cached or uncached address: the unit's key, site and address. A base outside the state with an offset into it is not seen,
-- nor is a range that begins below it.
stateNames :: [(a, Unit)] -> [Link] -> B.ByteString -> [(a, (Word32, Word32))]
stateNames units links boot =
  [ (key, (at, named)) | Name at named how _ <- addressNames links boot, how /= Jump, (key, unit) <- units, inState unit named, not (inCode unit at), (at, named) `notElem` unitPointers unit ]
  where
    uncached a = a .|. 0x40000000
    inState unit a = any (\(from, to) -> uncached a >= uncached from && uncached a < uncached to && a < 0x42000000) (unitState unit) && uncached a `notElem` map uncached (unitShares unit)

-- | The constants and register pairs outside the unit, its @unitPointers@ and its @unitNumbers@ that hold the address of an instruction in its
-- code past its entries: site and value.
strayPointers :: Unit -> [Link] -> B.ByteString -> [(Word32, Word32)]
strayPointers unit links boot =
  [ (at, named) | Name at named how linked <- addressNames links boot, how `elem` [Constant, Pair], named .&. 3 == 0, pastEntries unit at named
  , not (linked && named `elem` unitNumbers unit), not (within (unitTables unit) at) ]

inCode :: Unit -> Word32 -> Bool
inCode unit = within (unitCode unit)

within :: [(Word32, Word32)] -> Word32 -> Bool
within extents a = any (\(from, to) -> a >= from && a < to) extents

pastEntries :: Unit -> Word32 -> Word32 -> Bool
pastEntries unit at named = inCode unit named && named `notElem` unitEntries unit && not (inCode unit at) && (at, named) `notElem` unitPointers unit

-- | Whether the image with this digest, or one it was staged from, is marked. A receipt is an image's digest, its
-- parent's and its mark.
stagedFrom :: [(String, String, Bool)] -> String -> Bool
stagedFrom receipts image' = go [] [image']
  where
    go _ [] = False
    go seen (image : rest)
      | image `elem` seen = go seen rest
      | or [marked | (_, _, marked) <- named] = True
      | otherwise = go (image : seen) ([parent | (_, parent, _) <- named] ++ rest)
      where named = [receipt | receipt@(owned, _, _) <- receipts, owned == image]

-- | A start-up fault in an image with `taskCreation` placed: Task 9's creation answers -50, or a creation on core 1 meets
-- a `udf` between the critical pair's entry and exit.
data CreationControl = RefuseTimerTask | Core1Fault deriving (Eq, Show)

creationControls :: [(String, CreationControl)]
creationControls = [("refuse-timer-task", RefuseTimerTask), ("core1-fault", Core1Fault)]

-- | The control's words, its stub in the unit's fill. Refused: an image without this link of the unit.
creationControl :: CreationControl -> B.ByteString -> Either String [Change]
creationControl control boot = do
  stay <- jump entry submit
  let (site, held) = case control of RefuseTimerTask -> (entry, stay); Core1Fault -> (entered, 0xe1a0a000)
  enter <- jump site stub
  back <- jump (stub + 16) entered
  submitted <- jump (stub + 8) submit
  let code = case control of
        RefuseTimerTask -> [0xe1d0c0b0, 0xe35c0009, 0x1a000000 .|. submitted .&. 0xffffff, 0xe3e00031, 0xe12fff1e] -- ldrh r12, [r0]; cmp r12, #9; bne submit; mvn r0, #49; bx lr
        Core1Fault -> [0xe1a0a000, 0xee120e10, 0xe3041003, 0xe1500001, 0x0a000000 .|. (back + 1) .&. 0xffffff, bothTrap] -- mov r10, r0; mrc p14, 0, r0, c2, c0, 0; movw r1, #0x4003; cmp r0, r1; beq past the site
      changes = Change site held enter : [Change at bothTrap word | (at, word) <- zip [stub, stub + 4 ..] code, word /= bothTrap]
  forM_ changes $ \change -> unless (wordAt boot (changeAddress change) == changeOld change)
    (Left (hex (changeAddress change) ++ " does not hold the word the control replaces"))
  pure changes
  where
    entry = 0x725dd8; submit = 0x725ea4; entered = 0x725ed0; stub = 0x7260a4

-- | A status lamp that blinks green beside a frame. `BesideStatusFrames`: from the lamps' start, and core 0's status frames go
-- on after the start-up gate. The others: from the UI's first request for this lamp, with half-bits of one tick. `BesideFault`:
-- Task 1 then sleeps 300 ms and meets a `udf`. `BesideCore1Fault`: core 1 gets a call that is one, and core 0's timers go on.
data LampControl = BesideStatusFrames | BesideFault | BesideCore1Fault deriving (Eq, Show)

lampControls :: [(String, LampControl)]
lampControls = [("status-frames", BesideStatusFrames), ("fault", BesideFault), ("core1-fault", BesideCore1Fault)]

-- | The control over `lamps` or over stock's lamps. Its stub and core 1's call lie in the witness's retired runs.
lampControl :: LampControl -> B.ByteString -> Either String [Change]
lampControl control boot = do
  held <- call site stockCall
  first <- call (stub + 4) stockCall
  start <- call (stub + 24) 0x6a4d84
  enter <- call site stub
  after <- case control of
    BesideStatusFrames -> Right [0xe3a00000, 0xe8bd8010] -- mov r0, #0; pop {r4, pc}
    BesideFault -> do
      sleep <- call (stub + 32) 0x69b9c4
      Right [0xe3a00f4b, sleep, retiredTrap] -- mov r0, #300; bl; udf
    BesideCore1Fault -> do
      submit <- call (stub + 48) 0x6b0aa8
      -- mov r0, #1; movw r1, #; movt r1, #; mov r2, sp; mov r3, #8; bl; mov r0, #0; pop {r4, pc}
      Right [0xe3a00001, 0xe3041c48, 0xe340100d, 0xe1a0200d, 0xe3a03008, submit, 0xe3a00000, 0xe8bd8010]
  let blink = [0xe92d4010, first, 0xe3a00001, 0xe3a01000, 0xe3a02000 .|. milliseconds, 0xe3a03000 .|. milliseconds, start] -- push {r4, lr}; bl; mov r0, #1; mov r1, #0; mov r2, #; mov r3, #; bl
      changes = Change site held enter : others ++ [Change at retiredTrap word | (at, word) <- zip [stub, stub + 4 ..] (blink ++ after), word /= retiredTrap]
  forM_ (Change 0xd4c48 retiredTrap retiredTrap : changes) $ \change -> unless (wordAt boot (changeAddress change) == changeOld change)
    (Left (hex (changeAddress change) ++ " does not hold the word the control replaces"))
  pure changes
  where
    stub = 0x4b484
    retiredTrap = 0xe7f000f0
    (site, stockCall, milliseconds, others) = case control of
      BesideStatusFrames -> (0x73d00c, 0x6a4c20, 250, [Change 0xb2060c 0xf 0xe])
      _ -> (0xdb50f0, 0x6a4d84, 30, [Change 0xb20608 10 1])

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
