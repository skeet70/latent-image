-- | Owned units published over their own stock extents in a flat FFBOOT, and what every such stage refuses.
module Replacement.RootTask.InPlace
  ( Placed (..)
  , placeOver
  , trapsOver
  , linkedInto
  , trapRuns
  , closedStart
  , numberingPlaced
  , playbackPlaced
  , cardReadExtents
  , cardReadPlaced
  , applyChanges
  , spins
  , serviceStops
  , routingBody
  , settingsExtents
  , keepsStock
  , stockSpans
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
  , LampControl (..)
  , lampControls
  , lampControl
  , kernelWrappers
  , startUp
  , Stock (..)
  , startStock
  , unitPlaced
  , unitHeldStock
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
import Data.List (find, sortOn)
import Data.Maybe (fromMaybe)
import Data.Word (Word32, Word8)
import FujiAF.UpdateContainer (putWord32)
import Numeric (showHex)
import Replacement.DcfNumbering.Carrier (extentEnd, extentStart, inExtents)
import qualified Replacement.DcfNumbering.Carrier as Numbering
import Replacement.FixedImage.Layout (imageBase)
import Replacement.FixedImage.Record (Publication (..), reservationPublications)
import qualified Replacement.PlainOverlay.Stage as Plain
import qualified Replacement.PlainOverlay.Unit as Plain
import Replacement.RootTask.NandGuards (Change (..), call, jump, wordAt)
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

-- | A branch at a site into a range, end exclusive, and what it does there.
data Branch = Branch {branchSite :: Word32, branchInto :: (Word32, Word32), branchDoes :: String}
-- | Stock's sector read, then the bodies of the file service's retired position and select workers behind their entry
-- branches.
cardReadExtents :: [(Word32, Word32)]
cardReadExtents = [(0x6f4910, 0x6f4b2c), (0x718de8, 0x719098), (0x71909c, 0x719614)]

-- | The sector read (`//replacement/card_host`) over image 4, with `udf #0xde0` in every extent word its ELF leaves
-- undefined, and the spans its sections occupy.
cardReadPlaced :: B.ByteString -> E.Elf -> Either String ([Placed], [(Word32, Word32)])
cardReadPlaced image4 elf = do
  let sections = [(E.sectionAddress s, E.sectionAddress s + E.sectionSize s) | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0]
  forM_ sections $ \(low, high) -> unless (any (\(start, end) -> start <= low && high <= end) cardReadExtents)
    (Left ("the section at " ++ hex low ++ " leaves the sector read's extents"))
  pure ( [ Placed start (B.take (fromIntegral (end - start)) (B.drop (fromIntegral (start - image4Base)) image4))
             (B.pack [fromMaybe (unusedByte at) (E.byteAt elf at) | at <- [start .. end - 1]])
         | (start, end) <- cardReadExtents ]
       , sections )
  where unusedByte at = fromIntegral ((0xe7f0def0 :: Word32) `shiftR` (8 * fromIntegral (at .&. 3)))

-- | A linked unit's stock code extents in image 4, the stock RAM its state takes, its entries that other code calls, and
-- the words of its code that the parent and the twin hold for a guard. The unit also relies on stock at @unitReliesOn@.
-- @unitPointers@ are the words that name its code past its entries, or read as a branch there, and stay: site and address. The parent
-- may hold none of @unitExcludes@.
data Unit = Unit {unitCode, unitState :: [(Word32, Word32)], unitEntries :: [Word32], unitGuarded :: [Change], unitReliesOn, unitPointers :: [(Word32, Word32)], unitExcludes :: [Branch]}

-- | Tasks 6 and 9 with the timers, the delay and the interrupt attachment (`//replacement/time_services:in-place-image`).
timeServices :: Unit
timeServices = Unit
  { unitCode = [(0x64e918, 0x64ebd0), (0x69b1a0, 0x69c77c)]
  , unitState = [(0x954de4, 0x955180), (0x95ab1c, 0x95ada0)]
  , unitEntries = [0x64e918, 0x64eb20, 0x69b1a0, 0x69b228, 0x69b328, 0x69b7a4, 0x69b9c4, 0x69bdc0, 0x69c364, 0x69c3f8, 0x69c430, 0x69c4a4, 0x69c628]
  , unitGuarded = [], unitReliesOn = [], unitPointers = [(0xd686cc, 0x69b660)], unitExcludes = [] }

-- | Task creation and its storage release (`//replacement/task_submission:task-submission-image`).
taskCreation :: Unit
taskCreation = Unit {unitCode = [(0x725dd8, 0x72612c)], unitState = [], unitEntries = [0x725dd8, 0x726098], unitGuarded = [], unitReliesOn = [], unitPointers = [], unitExcludes = []}

-- | The SPI ports but for their DMA part (`//replacement/serial_port:in-place-image`), over the seven functions nothing
-- calls too. The guard is KD1's branch at the FIFO acknowledge; its way back, its row in the address list and its site row
-- stay. Stock keeps the DMA part, which shares the port table, and reads the descriptor table the unit has a copy of.
serialPort :: Unit
serialPort = Unit
  { unitCode = [(0x64a614, 0x64c61c), (0x64d1f0, 0x64dc00)]
  , unitState = []
  , unitEntries = [0x64a65c, 0x64bd1c, 0x64bf40, 0x64c1cc, 0x64c4e0, 0x64d1f0, 0x64d29c]
  , unitGuarded = [Change 0x64c5e0 0xe1833001 0xea128bd3]
  , unitReliesOn = [(0x64c61c, 0x64d1f0), (0x7c884c, 0x7c8a44)]
  , unitPointers = [(0xaef5dc, 0x64c5e4), (0xaf047c, 0x64c5e0), (0xaf09c4, 0x64c5e0), (0x8110c8, 0x64bff0)], unitExcludes = [] }

-- | The keys, dials and shutter button (`//replacement/input_driver:in-place-image`). The unit relies on stock's power
-- interrupt handler and its attach, which set the power word's countdown, on the tables of handlers and keys with the two
-- triplet pointers it has no code for, and on the table of interrupt pads. The two pointers are 16-bit samples in two
-- copies of one table.
input :: Unit
input = Unit
  { unitCode = [(0x6a03f0, 0x6a1b40), (0x6a1c50, 0x6a299c), (0x6a2d00, 0x6a3698), (0x6a3b4c, 0x6a3f1c), (0x6a406c, 0x6a4310)]
  , unitState = [(0x91a6bc, 0x91a760), (0x91690c, 0x917c10)]
  , unitEntries = [ 0x6a0bb0, 0x6a0cc4, 0x6a0d00, 0x6a0d40, 0x6a1ad0, 0x6a1c50, 0x6a1e5c, 0x6a27a8, 0x6a282c, 0x6a2d00, 0x6a2f44, 0x6a2f58, 0x6a2f6c, 0x6a2f80
                  , 0x6a2f94, 0x6a33f0, 0x6a3b4c, 0x6a406c ]
  , unitGuarded = []
  , unitReliesOn = [(0x6a00a8, 0x6a01c0), (0x7c9124, 0x7c94f0), (0x82809c, 0x828510)]
  , unitPointers = [(0x7e6b74, 0x6a113c), (0x80ca54, 0x6a113c), (0x7dd6c8, 0x6a2e54), (0xb50bf4, 0x6a24d0)], unitExcludes = [] }

-- | The clock levels, gates and AV clock (`//replacement/clocks:in-place-image`). The pointer is a word of noise. The wait
-- for the AV clock masks core 0 and holds the cross-core lock for up to 100 ms, which core 1's fault path does not allow.
clocks :: Unit
clocks = Unit
  { unitCode = [(0x649624, 0x64a614)]
  , unitState = [(0x409c1e30, 0x409c2644)]
  , unitEntries = [0x649624, 0x64982c, 0x649988, 0x6499d0, 0x649ab0, 0x649c4c, 0x649ddc, 0x64a010]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0x10dcbac, 0x649fa8)]
  , unitExcludes =
      [ Branch 0xb2ac58 faultPath "switches the camera off after 50 ms without a tick of core 0"
      , Branch 0xb2a0e0 faultPath "switches the camera off after 60 ms of core 1's wait for a lock" ] }
  where faultPath = (0xb35800, 0xb35900)

-- | The ADC's start and its reader (`//replacement/adc:in-place-image`). The pointer is a word of a table of numbers.
adc :: Unit
adc = Unit
  { unitCode = [(0x649070, 0x649624)]
  , unitState = [(0x943248, 0x943250)]
  , unitEntries = [0x649070, 0x6490dc, 0x6495b8]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0x7a1fd0, 0x649393)]
  , unitExcludes = [] }

-- | The companion chip, the date from its counter, and the pads' start and release (`//replacement/clock_chip:in-place-image`).
-- The word at @0x6a59b8@ is the persistence guard's branch, which comes back to the next. The pointers are the return
-- addresses its two lists of admitted writes name.
clockChip :: Unit
clockChip = Unit
  { unitCode = [(0x656788, 0x656a34), (0x6a5634, 0x6a59b8), (0x6a59bc, 0x6a6124)]
  , unitState = [(0x89f814, 0x89f830)]
  , unitEntries = [ 0x656788, 0x6568ec, 0x6a5634, 0x6a564c, 0x6a5664, 0x6a567c, 0x6a5694, 0x6a56ac, 0x6a56dc, 0x6a570c, 0x6a5724, 0x6a5920, 0x6a59bc, 0x6a5be8
                  , 0x6a5c08, 0x6a5ce8, 0x6a5ed0, 0x6a5ff0, 0x6a602c, 0x6a6050, 0x6a6074, 0x6a60b4 ]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0xaf049c, 0x6a5c90), (0xaf04ac, 0x6a5b34), (0xaf0e5c, 0x6a5c90), (0xaf0e6c, 0x6a5b34), (0xaf0f1c, 0x6a5c00)]
  , unitExcludes = [] }

-- | The status lamp and the front light (`//replacement/lamps:in-place-image`). The pointers are stock's tables of lights and
-- of timer handlers, which only the retired code reads.
lamps :: Unit
lamps = Unit
  { unitCode = [(0x69c77c, 0x69c9f8), (0x6a4660, 0x6a5634)]
  , unitState = [(0x916560, 0x916624)]
  , unitEntries = [0x6a4c20, 0x6a4c94, 0x6a4d84, 0x6a561c]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0x7c96e8 + 56 * row + 8, 0x69c77c) | row <- [0, 2, 3, 4, 5, 6, 7, 9, 10, 11, 13]]
      ++ zip [0x828538, 0x82853c ..] [0x6a4a8c, 0x6a4a70, 0x6a4a54, 0x6a4a38, 0x6a4a1c, 0x6a4a1c]
      ++ [(0x10a0740, 0x6a4c90), (0x10a2c9c, 0x6a55c4)]
  , unitExcludes = [] }

-- | The television's driver and the forwarders that alone call it (`//replacement/hdmi:in-place-image`). The pointers are
-- stock's table of its messages and states, which only the retired task reads, four copies in Thumb code (@ldm@, @stm@), two
-- texts and a word of a table of numbers.
television :: Unit
television = Unit
  { unitCode = [(0x6ce82c, 0x6ce8f0), (0x6d4834, 0x6d6e70)]
  , unitState = [(0x93a760, 0x93a80c)]
  , unitEntries = [0x6ce82c, 0x6ce84c, 0x6ce860, 0x6ce870, 0x6ce8a0, 0x6ce8b0]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers =
      [ (0xb6e354, 0x6ce890), (0xb89068, 0x6ce890), (0xbb0ef0, 0x6ce894), (0xbcb08c, 0x6ce890), (0xe540b4, 0x6d6300), (0xe540cc, 0x6d6200)
      , (0x1385588, 0x6d6574), (0x7aa008, 0x6d6000), (0x1097330, 0x6d6bb0), (0x109a6a8, 0x6d6a4c) ]
      ++ [ (0x7cfb14, 0x6d6c88), (0x7cfb38, 0x6d5b6c), (0x7cfb5c, 0x6d60c8), (0x7cfb60, 0x6d60a8), (0x7cfb64, 0x6d6088), (0x7cfb68, 0x6d605c)
        , (0x7cfb6c, 0x6d6030), (0x7cfb70, 0x6d6004), (0x7cfb74, 0x6d5ff4), (0x7cfb78, 0x6d6c10), (0x7cfb84, 0x6d5f18), (0x7cfb88, 0x6d6818)
        , (0x7cfb8c, 0x6d4a60), (0x7cfb94, 0x6d658c), (0x7cfb98, 0x6d6b50), (0x7cfbb4, 0x6d5e44), (0x7cfbe4, 0x6d69e0) ]
  , unitExcludes = [] }

-- | The camera's clock with its task (`//replacement/calendar:in-place-image`).
calendar :: Unit
calendar = Unit
  { unitCode = [(0x69d2e8, 0x69da38), (0x6b0e74, 0x6b21e0)]
  , unitState = [(0x409c3498, 0x409c34cc)]
  , unitEntries = [0x69d2e8, 0x69d2f8, 0x69d308, 0x69d318, 0x69d328, 0x69d338, 0x69d348, 0x69d358, 0x69d384, 0x69d534, 0x69d56c, 0x69d894, 0x6b2014]
  , unitGuarded = [], unitReliesOn = [], unitPointers = [], unitExcludes = [] }

-- | The message, handle and delay wrappers (`//replacement/startup_services:wrappers-image`).
kernelWrappers :: Unit
kernelWrappers = Unit
  { unitCode = [(0x65722c, 0x6574b4), (0x723ffc, 0x7240c8), (0x72503c, 0x725214), (0x725318, 0x725424)], unitState = []
  , unitEntries = [0x65722c, 0x657384, 0x65744c, 0x723ffc, 0x72503c, 0x725318]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0xdad714, 0x657270), (0x69ce78, 0x657300)] -- the text "pre", and stock's start-up, which `startUp` replaces
  , unitExcludes = [] }

-- | The start-up phases and the kernel install (`//replacement/startup_services:start-image`), with the space the
-- wrappers leave free.
startUp :: Unit
startUp = Unit {unitCode = [wrapperSpace, (0x69cdf8, 0x69cf84), (0x725a04, 0x725b54)], unitState = [], unitEntries = [0x69cdf8], unitGuarded = [], unitReliesOn = [], unitPointers = [], unitExcludes = []}

wrapperSpace :: (Word32, Word32)
wrapperSpace = (0x657300, 0x657384)

-- | Image 4 as a unit's parent and its twin hold it.
data Stock = Stock {parentImage4, twinImage4 :: B.ByteString}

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
unitPlaced unit image4 elf = do
  forM_ [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0] $ \s -> do
    let inside = any (\(from, to) -> E.sectionAddress s >= from && E.sectionAddress s + E.sectionSize s <= to)
        room = if E.sectionType s == 8 then unitState unit else unitCode unit
    unless (inside room) (Left ("section " ++ E.sectionName s ++ " leaves the unit's extents"))
  forM_ (unitEntries unit) $ \at -> unless (all (\i -> E.byteAt elf (at + i) /= Nothing) [0 .. 3]) (Left ("the link has no entry at " ++ hex at))
  held <- unitStock unit image4
  pure [ Placed from stock (B.pack [fromMaybe (byteOf bothTrap a) (E.byteAt elf a) | a <- [from .. to - 1]])
       | ((from, to), (_, stock)) <- zip (unitCode unit) held, to > from ]

-- | The unit's code as the parent holds it: stock with the guard's words.
unitStock :: Unit -> B.ByteString -> Either String [(Word32, B.ByteString)]
unitStock unit image4 = do
  forM_ (unitGuarded unit) $ \(Change at old _) -> unless (wordAt image4 (at - image4Base) == old) (Left ("stock has another word at " ++ hex at))
  let guarded = applyChanges image4 [Change (at - image4Base) old new | Change at old new <- unitGuarded unit]
  pure [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - image4Base)) guarded)) | (from, to) <- unitCode unit]

-- | Refused: an image that is not stock in the unit's code, but for the guard's words, and where the unit relies on it.
unitHeldStock :: Unit -> B.ByteString -> B.ByteString -> Either String ()
unitHeldStock unit image4 boot = do
  code <- unitStock unit image4
  keepsStock (code ++ [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - image4Base)) image4)) | (from, to) <- unitReliesOn unit]) boot

-- | The A32 branches in `censusImages`, outside the unit and its @unitPointers@, to a word of its code that is not an entry: site and target.
strayBranches :: Unit -> B.ByteString -> [(Word32, Word32)]
strayBranches unit boot =
  [ (at, target) | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], not (inUnit at)
  , Just target <- [branchTarget at (wordAt boot at)]
  , inUnit target, target `notElem` unitEntries unit, (at, target) `notElem` unitPointers unit ]
  where inUnit a = any (\(from, to) -> a >= from && a < to) (unitCode unit)

-- | What the image does at a branch of @unitExcludes@: site and effect.
excluded :: Unit -> B.ByteString -> [(Word32, String)]
excluded unit boot = [(at, does) | Branch at (from, to) does <- unitExcludes unit, Just target <- [branchTarget at (wordAt boot at)], target >= from, target < to]

-- | An A32 branch's target. `Nothing` for another word.
branchTarget :: Word32 -> Word32 -> Maybe Word32
branchTarget at word
  | word .&. 0x0e000000 /= 0x0a000000 || word >= 0xf0000000 = Nothing
  | otherwise = Just (at + 8 + 4 * field - (if field >= 0x800000 then 0x4000000 else 0))
  where field = word .&. 0xffffff

-- | The words, and the ends of A32 @movw@ and @movt@ pairs, in `censusImages` and outside the unit that name the unit's
-- state by its cached or uncached address: site and address.
stateNames :: Unit -> B.ByteString -> [(Word32, Word32)]
stateNames unit boot =
  [ (at, named) | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], not (inCode at)
  , let word = wordAt boot at, Just named <- [if inState word then Just word else find inState (addressPairs boot base at word)] ]
  where
    inCode a = any (\(from, to) -> a >= from && a < to) (unitCode unit)
    uncached a = a .|. 0x40000000
    inState a = any (\(from, to) -> uncached a >= uncached from && uncached a < uncached to && a < 0x42000000) (unitState unit)

-- | The addresses an A32 @movt@ in the image at @base@ makes with each @movw@ to its register in the 16 words before it, the
-- nearest first. None for another word.
addressPairs :: B.ByteString -> Word32 -> Word32 -> Word32 -> [Word32]
addressPairs boot base at word
  | word .&. 0x0ff00000 /= 0x03400000 = []
  | otherwise = [ immediate word * 0x10000 .|. immediate low | back <- [1 .. min 16 ((at - base) `div` 4)], let low = wordAt boot (at - 4 * back)
                , low .&. 0x0ff00000 == 0x03000000, low .&. 0xf000 == word .&. 0xf000 ]
  where immediate half = (half `shiftR` 4 .&. 0xf000) .|. (half .&. 0xfff)

-- | The words and the @movw@ and @movt@ pairs in `censusImages`, outside the unit and its @unitPointers@, that hold the
-- address of an instruction in its code past its entries: site and value.
strayPointers :: Unit -> B.ByteString -> [(Word32, Word32)]
strayPointers unit boot =
  [ (at, named) | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], let word = wordAt boot at
  , named <- word : take 1 (addressPairs boot base at word)
  , named .&. 3 == 0, inCode named, named `notElem` unitEntries unit, not (inCode at), (at, named) `notElem` unitPointers unit ]
  where inCode a = any (\(from, to) -> a >= from && a < to) (unitCode unit)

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
