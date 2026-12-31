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
  , imageInput
  , imageStatistics
  , withImage5
  , imageLevels
  , imageOutputs
  , imageParameters
  , imagePage11
  , kernelWrappers
  , startUp
  , Stock (..)
  , startStock
  , unitPlaced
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
import Data.List (find, sortOn)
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
-- @unitPointers@ are the words that name its code past its entries and stay: site and value. The parent
-- may hold none of @unitExcludes@. No entry goes deeper than @unitStack@ allows.
data Unit = Unit {unitCode, unitState :: [(Word32, Word32)], unitEntries :: [Word32], unitGuarded :: [Change], unitReliesOn, unitPointers :: [(Word32, Word32)], unitExcludes :: [Branch], unitStack :: [StackLimit]}

-- | The bytes that the unit's own frames may take below each of the entries, retained callees not counted.
data StackLimit = StackLimit {limitEntries :: [Word32], limitBytes :: Word32}

-- | Tasks 6 and 9 with the timers, the delay and the interrupt attachment (`//replacement/time_services:in-place-image`).
timeServices :: Unit
timeServices = Unit
  { unitCode = [(0x64e918, 0x64ebd0), (0x69b1a0, 0x69c77c)]
  , unitState = [(0x954de4, 0x955180), (0x95ab1c, 0x95ada0)]
  , unitEntries = [0x64e918, 0x64eb20, 0x69b1a0, 0x69b228, 0x69b328, 0x69b7a4, 0x69b9c4, 0x69bdc0, 0x69c364, 0x69c3f8, 0x69c430, 0x69c4a4, 0x69c628]
  , unitGuarded = [], unitReliesOn = [], unitPointers = [], unitExcludes = [], unitStack = [] }

-- | Task creation and its storage release (`//replacement/task_submission:task-submission-image`).
taskCreation :: Unit
taskCreation = Unit {unitCode = [(0x725dd8, 0x72612c)], unitState = [], unitEntries = [0x725dd8, 0x726098], unitGuarded = [], unitReliesOn = [], unitPointers = [], unitExcludes = [], unitStack = []}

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
  , unitPointers = [(0xaef5dc, 0x64c5e4), (0xaf047c, 0x64c5e0), (0xaf09c4, 0x64c5e0)], unitExcludes = [], unitStack = [] }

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
  , unitPointers = [(0x7e6b74, 0x6a113c), (0x80ca54, 0x6a113c)], unitExcludes = [], unitStack = [] }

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
      , Branch 0xb2a0e0 faultPath "switches the camera off after 60 ms of core 1's wait for a lock" ]
  , unitStack = [] }
  where faultPath = (0xb35800, 0xb35900)

-- | The ADC's start and its reader (`//replacement/adc:in-place-image`). The pointer is a word of a table of numbers.
adc :: Unit
adc = Unit
  { unitCode = [(0x649070, 0x649624)]
  , unitState = [(0x943248, 0x943250)]
  , unitEntries = [0x649070, 0x6490dc, 0x6495b8]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0x7a1fd0, 0x649393)]
  , unitExcludes = [], unitStack = [] }

-- | The image input block and Task 47's routes over it (`//replacement/image_input:in-place-image`). The pointers are pairs of 16-bit numbers, three-byte
-- numbers at 0xbda7c0 and Thumb code at 0xba0348.
imageInput :: Unit
imageInput = Unit
  { unitCode = [(0x65df68, 0x665224), (0xef077c, 0xef0854), (0xef0874, 0xef12f0), (0xef1b3c, 0xef2150)]
  , unitState = [(0x9431f8, 0x943248), (0x169c00c, 0x169c040)]
  , unitEntries = [ 0x65df68, 0x65e0c8, 0x65e1c4, 0x65e2c4, 0x65f0c8, 0x65f3d8, 0x65f51c, 0x65f7a4, 0x65f9c8, 0x65fbf4, 0x65fcb4, 0x65fd70, 0x660040, 0x66026c
                  , 0x66032c, 0x66049c, 0x661f3c, 0x662030, 0x6621a4, 0x662748, 0x662b60, 0x662e48, 0x662f10, 0x662fcc, 0x663040, 0x663204, 0x66382c, 0x663ad0
                  , 0x663cdc, 0x663d38, 0x6644c8, 0x664c28, 0x664c80, 0x664cd8, 0x664e14, 0x664ea8, 0x665088, 0x6651a4, 0x6651c8, 0xef0874, 0xef0890, 0xef08f0
                  , 0xef0910, 0xef0930, 0xef09dc, 0xef0a44, 0xef0aac, 0xef0ba0, 0xef0cbc, 0xef0e20, 0xef0f8c, 0xef1014, 0xef10c0, 0xef10f0, 0xef116c, 0xef12ac
                  , 0xef1b3c, 0xef1c44, 0xef1cd8, 0xef1e68, 0xef1f94, 0xef20b4, 0xef2114 ]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [ (0x7d6a60, 0x660044), (0x7df3fc, 0x660074), (0x7e5120, 0x660068), (0x7e9e18, 0x660074), (0x812a94, 0x660034), (0xba0348, 0x65f648), (0xbda7c0, 0x663b00)
                   , (0xef6c3c, 0x661320), (0xf56514, 0x660064), (0x1009d78, 0x660064), (0x1183870, 0x66005c), (0x12c6d34, 0x6643d4) ]
  , unitExcludes = []
  -- Half of what the emulator's stock left unused in a RAW shot: 492 bytes of the first task's stack, which runs the start-up,
  -- and 1,276 of Task 47's. Task 48 left 2,092, and the interrupt stack ends 3,444 below the deepest call of the unit.
  , unitStack = [StackLimit [0x662e48] 246, StackLimit [at | at <- unitEntries imageInput, at /= 0x662e48] 638] }

-- | The statistics block (`//replacement/image_statistics:in-place-image`). Root drives this block and the next two as well, so
-- their session records stay stock's. The pointers are the text "peg". The stacks are `imageInput`'s: the first task runs the
-- start-up, Task 47 the rest.
imageStatistics :: Unit
imageStatistics = Unit
  { unitCode = [(0x676054, 0x67c3e0)]
  , unitState = [(0x956690, 0x9566ac)]
  , unitEntries = [ 0x676054, 0x676104, 0x676254, 0x676344, 0x67647c, 0x6768f8, 0x676c18, 0x677014, 0x6771b0, 0x6774cc, 0x677698, 0x6777a4, 0x677888, 0x6783b0
                  , 0x678754, 0x6788e8, 0x6789b4, 0x678dc4, 0x678f60, 0x6792b4, 0x679490, 0x6798a0, 0x679a3c, 0x679c60, 0x679eac, 0x679fb0, 0x67a26c, 0x67a384
                  , 0x67a640, 0x67a80c, 0x67a930, 0x67aa54, 0x67ab78, 0x67ac9c, 0x67adc0, 0x67aee4, 0x67b08c, 0x67b194, 0x67b3ec, 0x67b510, 0x67b634, 0x67b73c
                  , 0x67b800, 0x67b878, 0x67ba44, 0x67bfdc ]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0xe49994, 0x676570), (0xe49aac, 0x676570)]
  , unitExcludes = []
  , unitStack = [StackLimit [0x676054] 246, StackLimit [at | at <- unitEntries imageStatistics, at /= 0x676054] 638] }

-- | The level block (`//replacement/image_levels:in-place-image`). The pointers are the text "tch". The stack is `imageInput`'s for Task 47.
imageLevels :: Unit
imageLevels = Unit
  { unitCode = [(0x684eb4, 0x688e7c)]
  , unitState = []
  , unitEntries = [ 0x684eb4, 0x685004, 0x685100, 0x685208, 0x6852ec, 0x6853d0, 0x6854b4, 0x685598, 0x6856cc, 0x68577c, 0x6858e0, 0x685a84, 0x685b94, 0x685dd0
                  , 0x68604c, 0x686308, 0x686560, 0x68661c, 0x6866d4, 0x686904, 0x686b54, 0x686e10, 0x6873b8, 0x687474, 0x68752c, 0x6879a8, 0x687ef0, 0x687fc8
                  , 0x688098, 0x6882f4, 0x688730, 0x6889f0, 0x688c44 ]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0x781e14, 0x686374), (0x13cdf68, 0x686374), (0x13ce05c, 0x686374), (0x13ce24c, 0x686374)]
  , unitExcludes = []
  , unitStack = [StackLimit (unitEntries imageLevels) 638] }

-- | The output channels' block (`//replacement/image_outputs:in-place-image`). The pointer is one of the three-byte numbers
-- `imageInput` has too. The stack is its limit for Task 47 and the interrupts.
imageOutputs :: Unit
imageOutputs = Unit
  { unitCode = [(0x671aa8, 0x6742cc)]
  , unitState = [(0x95ca48, 0x95ca68)]
  , unitEntries = [ 0x671aa8, 0x671bf8, 0x671cc0, 0x671e50, 0x671eec, 0x672044, 0x6720d8, 0x6721e8, 0x6722ec, 0x6724a8, 0x6725e0, 0x67266c, 0x672830, 0x672a50
                  , 0x672b2c, 0x672c84, 0x672fcc, 0x6730b4, 0x6732f0, 0x6734d4, 0x6736b4, 0x67395c, 0x673a6c, 0x673af8, 0x673b90, 0x673c28, 0x673db8, 0x673f1c
                  , 0x674254, 0x674290 ]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0xbda810, 0x673c00)]
  , unitExcludes = []
  , unitStack = [StackLimit (unitEntries imageOutputs) 638] }

-- | The parameter registers (`//replacement/image_parameters:in-place-image`), with the bodies of stock's that only its own ones
-- call. The pointers are a word of a table of numbers and the instruction `rsbeq r4, r9, r4`. The stack is `imageInput`'s for
-- Task 47.
imageParameters :: Unit
imageParameters = Unit
  { unitCode = [(0x6913a8, 0x693c94), (0x693df8, 0x6942e4), (0xd5d268, 0xd5d294), (0xd5dfd4, 0xd5dfec), (0xd5e1b8, 0xd5e564), (0xda21cc, 0xda24b4)]
  , unitState = []
  , unitEntries = [ 0x6913a8, 0x69191c, 0x691e28, 0x691f74, 0x692190, 0x6923d0, 0x6926e0, 0x692a88, 0x692b8c, 0x692ce8, 0x692e14, 0x69322c, 0x693390, 0x6934dc
                  , 0x693aec, 0xd5d268, 0xd5d27c, 0xd5dfd4, 0xd5e1b8, 0xd5e1d4, 0xd5e1f4, 0xd5e208, 0xd5e240, 0xd5e258, 0xd5e284, 0xd5e2d4, 0xd5e310, 0xd5e33c
                  , 0xd5e368, 0xd5e394, 0xd5e3c0, 0xd5e3ec, 0xd5e418, 0xd5e444, 0xd5e474, 0xd5e4a0, 0xd5e50c, 0xd5e538 ]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0x10896d4, 0x692f14), (0x13ffad0, 0x694004)]
  , unitExcludes = []
  , unitStack = [StackLimit (unitEntries imageParameters) 638] }

-- | The block at @0xfff11000@ (`//replacement/image_page_11:in-place-image`), with stock's setters that only its bodies call.
imagePage11 :: Unit
imagePage11 = Unit
  { unitCode = [(0x6707a0, 0x670810), (0x670860, 0x671118), (0x671204, 0x671300), (0x671450, 0x6717d0), (0x671934, 0x671994), (0x6719e0, 0x671aa8), (0xee8e88, 0xee92e4)]
  , unitState = [(0x169b3b4, 0x169b3f4)]
  , unitEntries = [0xee8e88, 0xee8eb8, 0xee9248, 0xee9280, 0xee92d0]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = []
  , unitExcludes = []
  , unitStack = [StackLimit (unitEntries imagePage11) 638] }

-- | The message, handle and delay wrappers (`//replacement/startup_services:wrappers-image`).
kernelWrappers :: Unit
kernelWrappers = Unit
  { unitCode = [(0x65722c, 0x6574b4), (0x723ffc, 0x7240c8), (0x72503c, 0x725214), (0x725318, 0x725424)], unitState = []
  , unitEntries = [0x65722c, 0x657384, 0x65744c, 0x723ffc, 0x72503c, 0x725318]
  , unitGuarded = [], unitReliesOn = []
  , unitPointers = [(0xdad714, 0x657270)] -- the text "pre"
  , unitExcludes = [], unitStack = [] }

-- | The start-up phases and the kernel install (`//replacement/startup_services:start-image`), with the space the
-- wrappers leave free.
startUp :: Unit
startUp = Unit {unitCode = [wrapperSpace, (0x69cdf8, 0x69cf84), (0x725a04, 0x725b54)], unitState = [], unitEntries = [0x69cdf8], unitGuarded = [], unitReliesOn = [], unitPointers = [], unitExcludes = [], unitStack = []}

wrapperSpace :: (Word32, Word32)
wrapperSpace = (0x657300, 0x657384)

-- | Stock from image 4's base to image 5's end, zeros between the two.
withImage5 :: B.ByteString -> B.ByteString -> B.ByteString
withImage5 image4 image5 = image4 <> B.replicate (fromIntegral (0xbf1a00 - image4Base) - B.length image4) 0 <> image5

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
unitStock unit image4 = do
  forM_ (unitGuarded unit) $ \(Change at old _) -> unless (wordAt image4 (at - image4Base) == old) (Left ("stock has another word at " ++ hex at))
  let guarded = applyChanges image4 [Change (at - image4Base) old new | Change at old new <- unitGuarded unit]
  pure [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - image4Base)) guarded)) | (from, to) <- unitCode unit]

-- | Refused: an image that is not stock in the unit's code, but for the guard's words, and where the unit relies on it.
unitHeldStock :: Unit -> B.ByteString -> B.ByteString -> Either String ()
unitHeldStock unit image4 boot = do
  code <- unitStock unit image4
  keepsStock (code ++ [(from, B.take (fromIntegral (to - from)) (B.drop (fromIntegral (from - image4Base)) image4)) | (from, to) <- unitReliesOn unit]) boot

-- | The A32 branches in `censusImages`, outside the unit, to a word of its code that is not an entry: site and target.
strayBranches :: Unit -> B.ByteString -> [(Word32, Word32)]
strayBranches unit boot =
  [ (at, target) | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], not (inUnit at)
  , Just target <- [branchTarget at (wordAt boot at)]
  , inUnit target, target `notElem` unitEntries unit ]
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
  , let word = wordAt boot at, Just named <- [if inState word then Just word else paired base at word] ]
  where
    inCode a = any (\(from, to) -> a >= from && a < to) (unitCode unit)
    uncached a = a .|. 0x40000000
    inState a = any (\(from, to) -> uncached a >= uncached from && uncached a < uncached to && a < 0x42000000) (unitState unit)
    immediate word = (word `shiftR` 4 .&. 0xf000) .|. (word .&. 0xfff)
    paired base at word
      | word .&. 0x0ff00000 /= 0x03400000 = Nothing
      | otherwise = find inState [immediate word * 0x10000 .|. immediate low | back <- [1 .. min 16 ((at - base) `div` 4)], let low = wordAt boot (at - 4 * back)
          , low .&. 0x0ff00000 == 0x03000000, low .&. 0xf000 == word .&. 0xf000]

-- | The words in `censusImages`, outside the unit and its @unitPointers@, that hold the address of an instruction in its
-- code past its entries: site and value.
strayPointers :: Unit -> B.ByteString -> [(Word32, Word32)]
strayPointers unit boot =
  [ (at, word) | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], let word = wordAt boot at
  , word .&. 3 == 0, inCode word, word `notElem` unitEntries unit, not (inCode at), (at, word) `notElem` unitPointers unit ]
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
