-- | Owned units published over their own stock extents in a flat FFBOOT, and what every such stage refuses.
module Replacement.RootTask.InPlace
  ( Placed (..)
  , placeOver
  , trapsOver
  , linkedInto
  , trapRuns
  , bothTrap
  , branchTarget
  , addressPairs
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
  , StockImage (..)
  , Unit (..)
  , Branch (..)
  , timeServices
  , taskCreation
  , serialPort
  , serialExchange
  , lensWatch
  , lensLink
  , lensData
  , lensRequests
  , lensControl
  , input
  , clocks
  , adc
  , clockChip
  , lamps
  , television
  , calendar
  , keySounds
  , LampControl (..)
  , lampControls
  , lampControl
  , kernelWrappers
  , startUp
  , flickerDetector
  , captureFloor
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
  , unitHeldStock
  , strayBranches
  , strayPointers
  , unreadNames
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

-- | The stock image a unit replaces code in.
data StockImage = LoaderA | LoaderB | Image4 | Image5 deriving (Eq, Show)

stockBase :: StockImage -> Word32
stockBase LoaderA = 0x40000
stockBase LoaderB = 0xd0000
stockBase Image4 = image4Base
stockBase Image5 = 0xbf1a00

-- | A linked unit's stock code extents, the stock RAM its state takes, its entries that other code calls, and the words of
-- its code that the parent and the twin hold for a guard. The unit also relies on stock at @unitReliesOn@. @unitPointers@
-- are the words that name its code past its entries, or read as a branch there, and stay: site and address. @unitUnread@ is
-- stock code and tables that only the replaced code called or read. The parent may hold none of @unitExcludes@.
data Unit = Unit {unitImage :: StockImage, unitCode, unitState :: [(Word32, Word32)], unitEntries :: [Word32], unitGuarded :: [Change], unitReliesOn, unitPointers, unitUnread :: [(Word32, Word32)], unitExcludes :: [Branch]}

bare :: Unit
bare = Unit {unitImage = Image4, unitCode = [], unitState = [], unitEntries = [], unitGuarded = [], unitReliesOn = [], unitPointers = [], unitUnread = [], unitExcludes = []}

-- | Tasks 6 and 9 with the timers, the delay and the interrupt attachment (`//replacement/time_services:in-place-image`).
timeServices :: Unit
timeServices = bare
  { unitCode = [(0x64e918, 0x64ebd0), (0x69b1a0, 0x69c77c)]
  , unitState = [(0x954de4, 0x955180), (0x95ab1c, 0x95ada0)]
  , unitEntries = [0x64e918, 0x64eb20, 0x69b1a0, 0x69b228, 0x69b328, 0x69b7a4, 0x69b9c4, 0x69bdc0, 0x69c364, 0x69c3f8, 0x69c430, 0x69c4a4, 0x69c628]
  , unitPointers = [(0xd686cc, 0x69b660)] }

-- | The ports' DMA exchange (`//replacement/serial_port:exchange-image`).
serialExchange :: Unit
serialExchange = bare
  { unitCode = [(0x64c61c, 0x64d1f0)]
  , unitEntries = [0x64c61c]
  , unitUnread = [(0x7a22c4, 0x7a22d4)]
  , unitPointers = [(0x64a37c, 0x64c784), (0x64a6a0, 0x64cd50)] }

-- | The lens's supply, attachment and polling, task `0x63` (`//replacement/lens_watch:in-place-image`).
lensWatch :: Unit
lensWatch = bare
  { unitCode = [(0x6c1858, 0x6c5a7c)]
  , unitEntries = [0x6c2c08, 0x6c4ba4, 0x6c4bec, 0x6c4c24, 0x6c4c44, 0x6c4c68, 0x6c5768, 0x6c5808, 0x6c5870, 0x6c58d8, 0x6c5924, 0x6c59ac, 0x6c59ec, 0x6c5a54]
  , unitUnread = [(0x7cd1a4, 0x7cd33c)]
  , unitPointers = [(0x7a60f8, 0x6c2424), (0xb85d7c, 0x6c1eb0), (0xb88d6c, 0x6c4e94), (0x1090704, 0x6c4a80), (0x1093d90, 0x6c2880), (0x10c42a4, 0x6c4784)] }

-- | The link to the lens, task `0x62`, with its driver (`//replacement/lens_link:in-place-image`).
lensLink :: Unit
lensLink = bare
  { unitCode = [(0x6b7e38, 0x6b92cc), (0x6b94a0, 0x6b9f30), (0x6bda74, 0x6bf944)]
  , unitEntries = [0x6b8194, 0x6b8284, 0x6b83b4, 0x6b94a0, 0x6b9c68]
  , unitUnread = [(0x7cbe00, 0x7cbe9c), (0x7ccae0, 0x7cd15c)]
  , unitPointers = [(0x7b9180, 0x7cce00), (0x7c9f80, 0x7ccfb0), (0x1089634, 0x6bed74)] }

-- | The load of a lens's profile, task `0x64` (`//replacement/lens_data:in-place-image`).
lensData :: Unit
lensData = bare
  { unitCode = [(0x6bf944, 0x6c0948), (0x6c1444, 0x6c149c), (0x6c1630, 0x6c176c), (0x6c6abc, 0x6c6b08)]
  , unitEntries = [0x6c08ac, 0x6c1444, 0x6c1630, 0x6c16bc, 0x6c6abc]
  , unitUnread = [(0x6c0a90, 0x6c0b48), (0x6c0c98, 0x6c13f0)]
  , unitPointers = [(0x7d64fc, 0x6c0074), (0x7d69a8, 0x6c003c), (0x7e4c04, 0x6c00c4), (0x7e5658, 0x6c005c), (0x802e14, 0x6c074c), (0x803d68, 0x6c0048), (0xaec97c, 0x6c0048), (0xd691a8, 0x6c006c), (0x107017c, 0x6c006c), (0x1183dbc, 0x6c0064)] }

-- | The questions and orders to the lens (`//replacement/lens_requests:in-place-image`).
lensRequests :: Unit
lensRequests = bare
  { unitCode = [(0x6b9f30, 0x6b9ffc), (0x6ba1b4, 0x6ba4c0), (0x6ba648, 0x6ba6d4), (0x6bad28, 0x6badc8), (0x6bafa0, 0x6bb1c8), (0x6bb53c, 0x6bb5c8), (0x6bb9e8, 0x6bbb14), (0x6bbdc0, 0x6bbf00), (0x6bbfa0, 0x6bc224), (0x6bc538, 0x6bc6a8), (0x6bc798, 0x6bcaa4), (0x6bcb44, 0x6bce18), (0x6bceb8, 0x6bd334), (0x6bd45c, 0x6bd7b8), (0x6bd8d0, 0x6bd9a0)]
  , unitEntries = [0x6b9f30, 0x6ba3d8, 0x6ba44c, 0x6ba648, 0x6bad28, 0x6bafa0, 0x6bb050, 0x6bb128, 0x6bb53c, 0x6bbdc0, 0x6bbe60, 0x6bbfa0, 0x6bc050, 0x6bc0f8, 0x6bc184, 0x6bc538, 0x6bc61c, 0x6bc798, 0x6bc838, 0x6bc8d8, 0x6bca18, 0x6bcb44, 0x6bcbec, 0x6bcc78, 0x6bcd04, 0x6bcd90, 0x6bceb8, 0x6bcf44, 0x6bcfd0, 0x6bd088, 0x6bd140, 0x6bd1f8, 0x6bd2a8, 0x6bd45c, 0x6bd4e8, 0x6bd5b4, 0x6bd680, 0x6bd71c, 0x6bd8d0, 0x6bd934]
  , unitUnread = [(0x6c0c98, 0x6c13f0)] }

-- | What moves in the lens, with its limits (`//replacement/lens_control:in-place-image`).
lensControl :: Unit
lensControl = bare
  { unitCode = [(0x75e71c, 0x764a24), (0x764a3c, 0x76610c), (0x766228, 0x766494), (0x7680f4, 0x768170), (0x768188, 0x768584), (0x768cd0, 0x769318), (0x769e84, 0x76a348), (0x76a3d8, 0x76b3ac), (0x76b3cc, 0x76b4ec), (0x76b50c, 0x76b544), (0x76b564, 0x76b8e0), (0x76b900, 0x76b9d8), (0x76b9f8, 0x76c16c), (0x76c188, 0x76c360), (0x76c39c, 0x76ceb4)]
  , unitEntries = [0x75e838, 0x75f078, 0x75f1e4, 0x75f300, 0x75f3f4, 0x75f4ec, 0x75f680, 0x75f728, 0x75f7a8, 0x75fad4, 0x75fc50, 0x75fcd0, 0x75fe54, 0x766228, 0x76631c, 0x768da0, 0x76a1d8, 0x76a1ec, 0x76a20c, 0x76a224, 0x76a244, 0x76a258, 0x76a270, 0x76a290, 0x76a2b0, 0x76a2c8, 0x76a2dc, 0x76a2f8, 0x76a310, 0x76a328, 0x76a3d8, 0x76a42c, 0x76a490, 0x76a4a8, 0x76a5fc, 0x76a768, 0x76aab8, 0x76ac60, 0x76af94, 0x76b00c, 0x76b2d8, 0x76b3cc, 0x76b45c, 0x76b494, 0x76b4b4, 0x76b50c, 0x76b564, 0x76b8b4, 0x76b900, 0x76b9ac, 0x76b9f8, 0x76be84, 0x76bfb0, 0x76c068, 0x76c188, 0x76c318, 0x76c328, 0x76c338, 0x76c39c, 0x76c51c, 0x76c8f4, 0x76ca68, 0x76cbf0]
  , unitUnread = [(0x76610c, 0x766228), (0x769318, 0x769384), (0x76c16c, 0x76c188), (0x76ceb4, 0x76cee0), (0x76cee0, 0x76cf0c), (0x76cfec, 0x76cffc), (0x76d098, 0x76d0b0), (0x76d128, 0x76d14c), (0x76d14c, 0x76d170), (0x818e78, 0x819f40)]
  , unitPointers = [(0x7d66e0, 0x760024), (0x7dfc20, 0x75ec68), (0x7e06c4, 0x7600b8), (0x7e0794, 0x760034), (0x7e50bc, 0x760028), (0x7e52a0, 0x76009c), (0x811658, 0x762384), (0x812918, 0x76001c), (0xb70e48, 0x75e898), (0xba044c, 0x75f648), (0xef6c04, 0x761358), (0x1009d90, 0x760074), (0x101f380, 0x7622f8), (0x1021328, 0x7682a0), (0x10a4110, 0x76b948), (0x10a4194, 0x75ee00), (0x10a6708, 0x764b48), (0x10b9170, 0x762344), (0x10c5318, 0x765d94), (0x10c847c, 0x819492), (0x110cdfc, 0x760018), (0x1183fcc, 0x760070), (0x11844a8, 0x76006c), (0x1184834, 0x76006c), (0x1447c6c, 0x760000)] }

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
  , unitPointers = [(0x7e6b74, 0x6a113c), (0x80ca54, 0x6a113c), (0x7dd6c8, 0x6a2e54), (0xb50bf4, 0x6a24d0)] }

-- | The clock levels, gates and AV clock (`//replacement/clocks:in-place-image`). The pointer is a word of noise. The wait
-- for the AV clock masks core 0 and holds the cross-core lock for up to 100 ms, which core 1's fault path does not allow.
clocks :: Unit
clocks = bare
  { unitCode = [(0x649624, 0x64a614)]
  , unitState = [(0x409c1e30, 0x409c2644)]
  , unitEntries = [0x649624, 0x64982c, 0x649988, 0x6499d0, 0x649ab0, 0x649c4c, 0x649ddc, 0x64a010]
  , unitPointers = [(0x10dcbac, 0x649fa8)]
  , unitExcludes =
      [ Branch 0xb2ac58 faultPath "switches the camera off after 50 ms without a tick of core 0"
      , Branch 0xb2a0e0 faultPath "switches the camera off after 60 ms of core 1's wait for a lock" ] }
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
  , unitEntries = [ 0x656788, 0x6568ec, 0x6a5634, 0x6a564c, 0x6a5664, 0x6a567c, 0x6a5694, 0x6a56ac, 0x6a56dc, 0x6a570c, 0x6a5724, 0x6a5920, 0x6a59bc, 0x6a5be8
                  , 0x6a5c08, 0x6a5ce8, 0x6a5ed0, 0x6a5ff0, 0x6a602c, 0x6a6050, 0x6a6074, 0x6a60b4 ]
  , unitPointers = [(0xaf049c, 0x6a5c90), (0xaf04ac, 0x6a5b34), (0xaf0e5c, 0x6a5c90), (0xaf0e6c, 0x6a5b34), (0xaf0f1c, 0x6a5c00)] }

-- | The status lamp and the front light (`//replacement/lamps:in-place-image`). The pointers are stock's tables of lights and
-- of timer handlers, which only the retired code reads.
lamps :: Unit
lamps = bare
  { unitCode = [(0x69c77c, 0x69c9f8), (0x6a4660, 0x6a5634)]
  , unitState = [(0x916560, 0x916624)]
  , unitEntries = [0x6a4c20, 0x6a4c94, 0x6a4d84, 0x6a561c]
  , unitPointers = [(0x7c96e8 + 56 * row + 8, 0x69c77c) | row <- [0, 2, 3, 4, 5, 6, 7, 9, 10, 11, 13]]
      ++ zip [0x828538, 0x82853c ..] [0x6a4a8c, 0x6a4a70, 0x6a4a54, 0x6a4a38, 0x6a4a1c, 0x6a4a1c]
      ++ [(0x10a0740, 0x6a4c90), (0x10a2c9c, 0x6a55c4)] }

-- | The television's driver and the forwarders that alone call it (`//replacement/hdmi:in-place-image`). The pointers are
-- stock's table of its messages and states, which only the retired task reads, four copies in Thumb code (@ldm@, @stm@), two
-- texts and a word of a table of numbers.
television :: Unit
television = bare
  { unitCode = [(0x6ce82c, 0x6ce8f0), (0x6d4834, 0x6d6e70)]
  , unitState = [(0x93a760, 0x93a80c)]
  , unitEntries = [0x6ce82c, 0x6ce84c, 0x6ce860, 0x6ce870, 0x6ce8a0, 0x6ce8b0]
  , unitPointers =
      [ (0xb6e354, 0x6ce890), (0xb89068, 0x6ce890), (0xbb0ef0, 0x6ce894), (0xbcb08c, 0x6ce890), (0xe540b4, 0x6d6300), (0xe540cc, 0x6d6200)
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
frameMeasurement = bare {unitImage = Image5, unitCode = [(0xf7448c, 0xf76414)], unitEntries = [0xf7448c], unitPointers = [(0xb521cc, 0xf761e4), (0xb63b6c, 0xf75a34)]}

-- | Message 0x3d01 (`//replacement/frame_measurement:evaluation-image`).
frameEvaluation :: Unit
frameEvaluation = bare {unitImage = Image5, unitCode = [(0xf7aa88, 0xf7e364)], unitEntries = [0xf7aa88]
  , unitPointers = [(0xb722f4, 0xf7aafc), (0xb80e48, 0xf7b144), (0xb815f4, 0xf7d738), (0xbc9e3c, 0xf7deec), (0x109b13c, 0xf7cb38)] }

-- | Message 0x3d02 (`//replacement/frame_measurement:balance-image`).
frameBalance :: Unit
frameBalance = bare {unitImage = Image5, unitCode = [(0xfe6cdc, 0xfe7300)], unitEntries = [0xfe6cdc]}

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
loaderHooks = [(0x40b58, 0xea2ba538), (0x40cf4, 0xeb0029d3), (0xd0b58, 0xeafdec5c), (0xd0cf4, 0xea2964c4)]

wrapperSpace :: (Word32, Word32)
wrapperSpace = (0x657300, 0x657384)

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

-- | The unit's code as the parent holds it: stock with the guard's words.
unitStock :: Unit -> B.ByteString -> Either String [(Word32, B.ByteString)]
unitStock unit stockImage = do
  forM_ (unitGuarded unit) $ \(Change at old _) -> unless (wordAt stockImage (at - base) == old) (Left ("stock has another word at " ++ hex at))
  let guarded = applyChanges stockImage [Change (at - base) old new | Change at old new <- unitGuarded unit]
  pure [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - base)) guarded)) | (from, to) <- unitCode unit]
  where base = stockBase (unitImage unit)

-- | The unit's second link over an image that holds its first one.
unitRelinked :: Unit -> B.ByteString -> E.Elf -> E.Elf -> Either String [Placed]
unitRelinked unit image4 old new = zipWith over <$> unitPlaced unit image4 old <*> unitPlaced unit image4 new
  where over before after = after {placedStock = placedOwned before}

-- | Refused: an image that is not stock in the unit's code, but for the guard's words, and where the unit relies on it.
unitHeldStock :: Unit -> B.ByteString -> B.ByteString -> Either String ()
unitHeldStock unit stockImage boot = do
  code <- unitStock unit stockImage
  keepsStock (code ++ [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - stockBase (unitImage unit))) stockImage)) | (from, to) <- unitReliesOn unit]) boot

-- | The A32 branches in `censusImages`, outside the unit and its @unitPointers@, to a word of its code that is not an entry: site and target.
strayBranches :: Unit -> B.ByteString -> [(Word32, Word32)]
strayBranches unit boot =
  [ (at, target) | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], not (inUnit at)
  , Just target <- [branchTarget at (wordAt boot at)]
  , inUnit target, target `notElem` unitEntries unit, (at, target) `notElem` unitPointers unit, not (within (unitUnread unit) at) ]
  where inUnit = within (unitCode unit)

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
  , named .&. 3 == 0, inCode named, named `notElem` unitEntries unit, not (inCode at), (at, named) `notElem` unitPointers unit, not (within (unitUnread unit) at) ]
  where inCode = within (unitCode unit)

-- | What outside the unit and its @unitUnread@ calls or names a place in the latter: site and address.
unreadNames :: Unit -> B.ByteString -> [(Word32, Word32)]
unreadNames unit boot =
  [ (at, named) | not (null (unitUnread unit)), (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], not (within (unitCode unit ++ unitUnread unit) at)
  , let word = wordAt boot at, named <- word : maybe id (:) (branchTarget at word) (take 1 (addressPairs boot base at word))
  , within (unitUnread unit) named, (at, named) `notElem` unitPointers unit ]

within :: [(Word32, Word32)] -> Word32 -> Bool
within extents a = any (\(from, to) -> a >= from && a < to) extents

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
