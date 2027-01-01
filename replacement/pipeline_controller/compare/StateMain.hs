{-# LANGUAGE OverloadedStrings #-}

-- | pipeline-controller-state RUNNER STOCK_FFBOOT PROBE_ELF RECORDING FAULTS OUTPUT
--
-- RECORDING is a native run of stock that traced `parameters` (0xed8b2c) and `status` (0xed8b6c) with the controller
-- state before and after each call. First stock's entries run natively on the recorded states and have to leave the
-- recorded RAM. Then the port runs beside them from the same states. A fault runs only in trials that execute its word, at
-- most 120.
module Main (main) where

import qualified ArmElf as E
import Control.Exception (evaluate)
import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, eitherDecodeFileStrict, encode, object, withArray, withObject, (.:), (.=))
import Data.Aeson.Types (Parser, parseEither, parseJSON)
import Data.Bits (shiftL, shiftR, testBit, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.IORef (modifyIORef', newIORef, readIORef)
import Data.List (isInfixOf, isPrefixOf, nub, nubBy, sort, transpose)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Text (Text)
import qualified Data.Vector as V
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Probe
import Replacement.FileService.Native
import System.Directory (createDirectoryIfMissing, doesPathExist, removeDirectoryRecursive)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>))
import System.IO (BufferMode (LineBuffering), hSetBuffering, stdout)

data Action = Start | Update | StopAfterFrame | StopNow | CompleteFrame deriving (Eq, Show)

data Switch = BeginFrame | Initialize | Open | Close | StartController | StopController | Terminate deriving (Eq, Show)

data Live = StartDisplay | ChangeDisplay | StopDisplayAfterFrame | StopDisplay | FirstPicture | SecondPicture | PlacePicture | ShowPicture | ArmTracking | SecondScanSize | SetSelection
  | StartReadoutPair | StopReadoutPair | ReadoutPicture | WatchDisplay | ForgetDisplay | PrepareDisplay | StartPrepared
  | SetLevelGrid | SetLightLevel | ArmFaceSearch | SearchFaces | StillSearchLevels | CompleteFaceSearch | CancelFaceSearch | CompleteCancel
  | AspectSum | LevelReached | LimitClass | LineLength | HoldOutput | ReleaseOutput
  | ReadParameters | ReadStatus | SensorMode | CommitDisplay | BeginDisplay
  | WindowScale | QuadSelection | EnabledQuad | RecordDecade | LevelPairFor | RecordMode | SummarizeStatistics
  | ResetFaces | ShutDownFaces | PeakActive | RaiseOperations | LowerOperations | SetAuxiliary | HoldFlashLine | RequestLine
  | PlaceWindows | PlaceConfigured | SetFilterLevel | ResetServices | OffRatio | StartGeometry | StartFaces | StopScannedAfterFrame | StopScanned | WhiteBalance | BlockExtent | TrackFaces
  deriving (Eq, Show)

liveEntry :: Live -> Word32
liveEntry entry = case entry of
  StartDisplay -> 0xed9040
  ChangeDisplay -> 0xed9378
  StopDisplayAfterFrame -> 0xed9474
  StopDisplay -> 0xed9514
  FirstPicture -> 0xed848c
  SecondPicture -> 0xed844c
  PlacePicture -> 0xeeb888
  ShowPicture -> 0xeeb75c
  ArmTracking -> 0xedb51c
  SecondScanSize -> 0xed95b4
  SetSelection -> 0xed8bac
  StartReadoutPair -> 0xed9af0
  StopReadoutPair -> 0xed9edc
  ReadoutPicture -> 0xed826c
  WatchDisplay -> 0xeeb7c0
  ForgetDisplay -> 0xeeb83c
  PrepareDisplay -> 0xed95cc
  StartPrepared -> 0xed98d4
  SetLevelGrid -> 0xeece1c
  SetLightLevel -> 0xeece40
  ArmFaceSearch -> 0xeece64
  SearchFaces -> 0xeed7e4
  StillSearchLevels -> 0xeed6f0
  CompleteFaceSearch -> 0xeede5c
  CancelFaceSearch -> 0xeececc
  CompleteCancel -> 0xeebb28
  AspectSum -> 0xedb140
  LevelReached -> 0xedb19c
  LimitClass -> 0xedb208
  LineLength -> 0xef68bc
  WindowScale -> 0xedb0bc
  QuadSelection -> 0xedb9fc
  EnabledQuad -> 0xedba78
  RecordDecade -> 0xef74d0
  LevelPairFor -> 0xef7570
  RecordMode -> 0xef7d1c
  SummarizeStatistics -> 0xedb05c
  HoldOutput -> 0xee40e8
  ReleaseOutput -> 0xee4128
  ReadParameters -> 0xed8af4
  ReadStatus -> 0xed8b10
  SensorMode -> 0xedb590
  CommitDisplay -> 0xeeb5b4
  BeginDisplay -> 0xed9864
  ResetFaces -> 0xeecddc
  ShutDownFaces -> 0xeecd94
  PeakActive -> 0xee9728
  RaiseOperations -> 0xef8b78
  LowerOperations -> 0xef8bc0
  SetAuxiliary -> 0xee8bc0
  HoldFlashLine -> 0xee8c18
  RequestLine -> 0xed8048
  PlaceWindows -> 0xeda9c4
  PlaceConfigured -> 0xedb160
  SetFilterLevel -> 0xedadf0
  ResetServices -> 0xeecbf4
  OffRatio -> 0xeec168
  StartGeometry -> 0xeeccc0
  StartFaces -> 0xeecc34
  StopScannedAfterFrame -> 0xed94f4
  StopScanned -> 0xed9594
  WhiteBalance -> 0xedb574
  BlockExtent -> 0xed8dc0
  TrackFaces -> 0xeecf78

-- | `SetService` is the probe's own step: it writes the geometry service's state.
data Settings = SetService | Parameters | Status | Third !Action | Primary !Action | Controller !Switch | Live !Live deriving (Eq, Show)

-- | What stock achieved in a step, in the order of the probe's bits.
data Effect = Succeeds | Starts | Stops | Delivers | Fills | Changes deriving (Bounded, Enum, Eq, Show)

effectsOf :: Word32 -> [Effect]
effectsOf bits = [effect | effect <- [minBound .. maxBound], testBit bits (fromEnum effect)]

-- | What stock has to achieve in at least one step without a refusal, for the comparison of an entry to count.
required :: Settings -> [Effect]
required entry = case entry of
  SetService -> []
  Parameters -> [Changes]
  Status -> [Changes]
  Third Update -> [Succeeds, Changes]
  Third action -> operation action
  Primary action -> operation action
  Controller BeginFrame -> [Changes]
  Controller Initialize -> [Changes]
  Controller StopController -> [Succeeds, Stops, Changes]
  Controller _ -> [Succeeds, Changes]
  Live StartDisplay -> operation Start
  Live StartPrepared -> operation Start
  Live BeginDisplay -> operation Start
  Live ResetFaces -> [Succeeds, Changes]
  Live ShutDownFaces -> [Succeeds, Changes]
  Live PeakActive -> [Fills]
  Live RaiseOperations -> [Succeeds]
  Live LowerOperations -> [Succeeds]
  Live SetAuxiliary -> [Fills, Changes]
  Live HoldFlashLine -> [Succeeds]
  Live RequestLine -> [Succeeds]
  Live PlaceWindows -> [Succeeds, Changes]
  Live PlaceConfigured -> [Succeeds, Changes]
  Live SetFilterLevel -> [Succeeds]
  Live ResetServices -> [Succeeds, Changes]
  Live OffRatio -> [Fills]
  Live StartGeometry -> [Succeeds, Changes]
  Live StartFaces -> [Succeeds]
  Live StopScannedAfterFrame -> [Succeeds, Changes]
  Live StopScanned -> operation StopNow
  Live WhiteBalance -> [Fills]
  Live BlockExtent -> [Fills]
  Live TrackFaces -> [Succeeds, Changes]
  Live ReadParameters -> [Fills]
  Live ReadStatus -> [Fills]
  Live SensorMode -> [Fills]
  Live StartReadoutPair -> operation Start
  Live StopDisplay -> operation StopNow
  Live FirstPicture -> operation CompleteFrame
  Live SecondPicture -> operation CompleteFrame
  Live ReadoutPicture -> operation CompleteFrame
  Live ShowPicture -> [Changes]
  Live ArmTracking -> [Fills]
  Live SecondScanSize -> [Fills]
  Live AspectSum -> [Fills]
  Live LevelReached -> [Fills]
  Live LimitClass -> [Fills]
  Live LineLength -> [Fills]
  Live WindowScale -> [Fills]
  Live QuadSelection -> [Fills]
  Live EnabledQuad -> [Fills]
  Live RecordDecade -> [Fills]
  Live LevelPairFor -> [Fills]
  Live RecordMode -> [Fills]
  Live SummarizeStatistics -> [Succeeds, Fills]
  Live StillSearchLevels -> [Succeeds, Fills, Changes]
  Live SetSelection -> [Changes]
  Live CompleteFaceSearch -> [Delivers, Changes]
  Live CompleteCancel -> [Delivers, Changes]
  Live _ -> [Succeeds, Changes]
  where
    operation action = case action of
      Start -> [Succeeds, Starts, Changes]
      StopNow -> [Succeeds, Stops, Changes]
      CompleteFrame -> [Delivers]
      _ -> [Succeeds, Changes]

-- | Trials in which stock has to start an output.
startsOutput :: Trial -> Bool
startsOutput trial = any (`isPrefixOf` name) ["channel-", "raw-", "display-", "readout-"] && not (any (`isInfixOf` name) ["-refused-", "-closed-"])
  where name = trialName trial

data Recorded = Recorded {recordedSettings :: !Settings, recordedBefore, recordedAfter :: !B.ByteString}

data Step = Step {stepSettings :: Settings, stepRefused :: Word32, stepRecord :: B.ByteString}

data Trial = Trial {trialName :: String, trialState :: B.ByteString, trialSteps :: [Step]}

data Finding = Stopped !String | Found {foundSteps, foundDifferent, foundOutgoing, foundRefusals :: !Word32, foundFirst :: ![Word32], foundState :: !B.ByteString, foundEffects :: ![Word32]}

stateAt, stateEnd, stepsAt, probeState, configuration, recordBytes, statusBytes, parameterBytes, parametersOffset, statusOffset :: Word32
stateAt = 0x1698a34
stateEnd = 0x169cefc
stepsAt = 0xd00000
probeState = 0xc40000
configuration = 0x1acd800
recordBytes = 0x12c
statusBytes = 200
parameterBytes = 0x48
parametersOffset = 0x169953c - stateAt
statusOffset = 0x1699584 - stateAt

-- | Stock's image task, whose words are listed when a trial reaches them.
unitStart, unitEnd :: Word32
unitStart = 0xed7588
unitEnd = 0xef8e00

-- | Stock code that the two entries reach, with its tables.
stockCode :: [(String, Extent)]
stockCode =
  [ ("copy", Extent 0x4357c 0x43620), ("word-divide", Extent 0x4d978 0x4db54), ("scan-limits", Extent 0x690924 0x690ce4)
  , ("configuration", Extent 0x69f8fc 0x6a0028), ("radial", Extent 0x6e30c4 0x6e3b38), ("text", Extent 0x721b04 0x72232c)
  , ("interface", Extent 0x73abec 0x7411c4), ("interface-rest", Extent 0x741604 0x741c7c), ("interface-end", Extent 0x741f50 0x742250), ("index", Extent 0x74677c 0x74f000), ("lens-zones", Extent 0x772f28 0x7730c8)
  , ("scan-limit-tables", Extent 0x824bc4 0x828094), ("runtime", Extent 0x894778 0x89cb00), ("light-sources", Extent 0x940b00 0x940d00)
  , ("scan-take", Extent 0xd5d25c 0xd5d268), ("scan", Extent 0xd5d294 0xd5e1d4), ("scan-parts", Extent 0xd5e208 0xd6c000), ("scan-settings", Extent 0xd77590 0xd7a000), ("payloads", Extent 0xda0758 0xda2600)
  , ("gains", Extent 0xdaa46c 0xdac100), ("controller", Extent 0xed7588 0xede4b8), ("controller-rest", Extent 0xede4e0 0xef7900), ("record-mode", Extent 0xef7a90 0xef8c08), ("face-adjustments", Extent 0xf5ee68 0xf5f324)
  , ("levels", Extent 0x10033fc 0x1023000) ]

-- | The parts of the configuration that the entries read.
configurationParts :: [(String, Extent)]
configurationParts =
  -- For a mode without gains stock reads the byte before the configuration; it is 0 here.
  [("before-configuration", Extent (configuration - 16) configuration)]
  ++ [("configuration-" ++ hex low, Extent (configuration + low) (configuration + high)) | (low, high) <- [(0, 0x60000), (0xf8000, 0xfa000), (0x1f0000, 0x1f2000), (0x3e0000, 0x3e8000), (0x400000, 0x410000)]]

-- | Stock's check at 0xede4b8 reads and writes an unaligned word, which the runner refuses.
bytewise :: (Word32, String)
bytewise = (0xede4b8, "xm1_adjust_bytewise")

-- | Stock's entry and the function that records it.
outgoing :: [(Word32, String)]
outgoing =
  [ (0xd9f7c0, "xm1_record_enable"), (0xd9f7d8, "xm1_record_disable"), (0xd9f828, "xm1_record_apply"), (0xd9fd54, "xm1_record_configure")
  , (0xda027c, "xm1_record_format"), (0xd5e1d4, "xm1_record_attach"), (0xd5e1f4, "xm1_record_restore"), (0xd5d268, "xm1_record_release")
  , (0xd9edac, "xm1_record_acquire"), (0xd9f0b0, "xm1_record_start"), (0xd9f504, "xm1_record_stop"), (0xda0320, "xm1_record_filter_count")
  , (0xd9fce8, "xm1_record_read_filter"), (0xd9fbc4, "xm1_record_write_filter"), (0xd9ffe8, "xm1_record_collect"), (0xd5d244, "xm1_record_take_hardware")
  , (0xda035c, "xm1_record_point"), (0xda03fc, "xm1_record_point_mode"), (0x7411c4, "xm1_record_attach_handler"), (0x74140c, "xm1_record_detach_handler")
  , (0xd9ed60, "xm1_record_forget"), (0xd9ef3c, "xm1_record_release_stages"), (0xd9f0a0, "xm1_record_settle"), (0xd5d27c, "xm1_record_release_capture")
  , (0x75e6d8, "xm1_record_reserve_region"), (0x75e704, "xm1_record_register_region"), (0x75e6f0, "xm1_record_release_region")
  , (0x6c7318, "xm1_record_watch_display"), (0x6c75f0, "xm1_record_forget_display")
  , (0x106636c, "xm1_record_search_faces"), (0x106638c, "xm1_record_query_areas"), (0x106639c, "xm1_record_cancel_search")
  , (0x741ee0, "xm1_record_read_converter")
  , (0x6cfed0, "xm1_record_display_quad"), (0x6cfe14, "xm1_record_display_channel"), (0x6d0000, "xm1_record_display_layout"), (0x6d1b24, "xm1_record_display_graphic")
  , (0x6cffbc, "xm1_record_display_bits"), (0x6d0244, "xm1_record_display_selection"), (0x6d1520, "xm1_record_display_selected"), (0x6d0ee4, "xm1_record_display_colour")
  , (0x6d01bc, "xm1_record_display_value"), (0x6cfcf4, "xm1_record_display_event")
  , (0x106637c, "xm1_record_reset_faces"), (0x106635c, "xm1_record_shut_down_faces"), (0x106631c, "xm1_record_start_geometry"), (0x10663e0, "xm1_record_start_faces"), (0x10663d0, "xm1_record_track_faces"), (0x723a14, "xm1_record_configure_task"), (0x6b7820, "xm1_record_read_peak_state"), (0x741c7c, "xm1_record_set_pin"), (0x6d0f6c, "xm1_record_line_request"), (0xd9fc84, "xm1_record_filter_level")
  , (0x7235d8, "xm1_record_enter_critical"), (0x7236b0, "xm1_record_leave_critical") ]

ramRegions :: [(String, Word32, Word32)]
ramRegions =
  [ ("grants", 0x14c0500, 0x40), ("payload-buffers", 0x14c5900, 0x13700), ("quad-hold", 0x1690400, 0x40), ("levels-state", 0x16f8500, 0x200) ]

-- | From here on a step's number of the refused call is the count of faces the service answers, 0xff for "none".
answeredAreas :: Word32
answeredAreas = 0x100

gridsAt :: Word32
gridsAt = 0xd20000

-- | 16 by 16 levels each: flat, below the limit of contrast, then edges in each direction, single cells and any levels.
levelGrids :: [B.ByteString]
levelGrids =
  [ grid (\_ _ -> 7), grid (\row column -> noise row column `mod` 340), grid (\_ column -> if column < 8 then 0 else 400), grid (\row _ -> if row < 9 then 500 else 100)
  , grid (cell 7 7 600), grid (cell 2 13 380), grid (cell 13 13 0xfc7c), grid (cell 1 5 3000), grid (cell 13 14 2000), grid (\row column -> if row + column > 15 then 700 else 0)
  , grid (\row column -> noise row column), grid (\row column -> if even (row + column) then 0x7000 else 0x9000) ]
  where
    grid :: (Word32 -> Word32 -> Word32) -> B.ByteString
    grid level = B.concat [half (level row column) | row <- [0 .. 15], column <- [0 .. 15 :: Word32]]
    cell :: Word32 -> Word32 -> Word32 -> Word32 -> Word32 -> Word32
    cell atRow atColumn value row column = if row == atRow && column == atColumn then value else 0
    noise row column = draws (row * 16 + column + 1) !! 3

slice :: Word32 -> Word32 -> B.ByteString -> B.ByteString
slice from size = B.take (fromIntegral size) . B.drop (fromIntegral from)

-- | Reads of a named sample, and the calls in their order.
recording :: Value -> Either String (M.Map (Text, Int) (Word32, B.ByteString), [Recorded])
recording = parseEither $ withObject "run" $ \run -> do
  samples <- (run .: "samples" :: Parser [Value]) >>= mapM (withObject "sample" $ \sample -> do
    label <- sample .: "label"
    reads' <- (sample .: "reads" :: Parser [Value]) >>= mapM (withObject "read" $ \one -> (,) <$> (read <$> one .: "address") <*> (hexBytes <$> one .: "bytes"))
    pure [((label, index), one) | (index, one) <- zip [0 ..] reads'])
  sites <- (run .: "sites" :: Parser [Value]) >>= mapM (withArray "site" $ \row -> do
    core <- parseJSON (row V.! 1) :: Parser Int
    label <- parseJSON (row V.! 2) :: Parser Text
    spans <- if label `elem` ["parameters", "parameters-done", "status", "status-done"] then parseJSON (row V.! 5) else pure []
    pure (core, label, slice 0 (stateEnd - stateAt) (B.concat (map hexBytes spans))))
  let settle (open, done) (core, label, state) = case label of
        "parameters" -> (M.insert (core, True) state open, done)
        "status" -> (M.insert (core, False) state open, done)
        "parameters-done" -> close Parameters (core, True)
        "status-done" -> close Status (core, False)
        _ -> (open, done)
        where
          close settings key = case M.lookup key open of
            Just before | not (B.null before), not (B.null state) -> (M.delete key open, Recorded settings before state : done)
            _ -> (M.delete key open, done)
  pure (M.fromList (concat samples), reverse (snd (foldl' settle (M.empty, []) sites)))

recordOf :: Settings -> B.ByteString -> B.ByteString
recordOf Parameters state = slice parametersOffset parameterBytes state <> B.replicate (fromIntegral (recordBytes - parameterBytes)) 0
recordOf Status state = slice statusOffset statusBytes state
recordOf _ _ = B.empty

-- | The record of a recorded call, from what stock took of it. Stock takes the words at 0x90 and 0x94 only with 0x8c at 1,
-- which it clears.
taken :: Recorded -> B.ByteString
taken (Recorded Parameters _ after) = recordOf Parameters after
taken (Recorded _ before after)
  | tracked before == tracked after = recordOf Status after
  | otherwise = putAt 0x8c (word 1) (recordOf Status after)
  where tracked = slice (statusOffset + 0x90) 8

-- | States that the recording does not hold, made from one it holds.
variants :: B.ByteString -> [(String, B.ByteString)]
variants state =
  [ (label ++ "-" ++ show index, foldl' (\bytes (at, new) -> putAt (at - stateAt) new bytes) state patches)
  | (label, choices) <- [("primary", primary), ("scanning", scanning), ("alternative", alternative), ("radial", radial), ("holding", holding), ("callbacks", callbacks)], (index, patches) <- zip [0 :: Int ..] choices ]
  where
    controller = 0x1698a50
    flag at bits = (at, B.map (.|. bits) (slice (at - stateAt) 1 state))
    primary =
      [ [ (controller + 0x4, word 1), flag stateAt 0x02, (controller + 0xb0, word mode), (controller + 0xbc, words32le [top, left, width, height]), blocks, (controller + 0xdc, words32le [format, scale]) ]
      | (mode, top, left, width, height, format, scale) <-
          [(0, 0x40, 0x60, 4896, 3264, 0, 0), (1, 0x43, 0x61, 4896, 3264, 1, 1), (2, 0x11, 0x23, 2448, 1632, 2, 2), (3, 7, 9, 1632, 1088, 1, 3), (4, 0, 0, 640, 480, 0, 4), (5, 0x105, 0x207, 4896, 2760, 3, 5)] ]
    -- Stock divides by the first of these bytes in 0xee71fc and traps on 0. The port does not divide.
    blocks = (controller + 0xd8, B.pack [2, 3])
    -- Which of the two scan operations run, and which of the two scans are claimed and kept up to date.
    scans running claimed =
      [ (controller + 0x100, word (running .&. 1)), (controller + 0x300, word (running `shiftR` 1)), (0x169964c + 0x8, words32le [claimed .&. 1, claimed `shiftR` 1])
      , (stateAt + 0xd, B.map (\bits -> bits .&. 0xfc .|. fromIntegral claimed) (slice 0xd 1 state)), flag (stateAt + 0x4) 0x1e ]
    scanning = [scans running claimed | (running, claimed) <- [(1, 1), (1, 2), (2, 3), (3, 3)]]
    -- Stages claimed one by one, and stages held or released again.
    holding =
      [ scans 1 3 ++ [(stateAt + 0xc, B.pack [claims, 0x07]), (stateAt + 0x2, B.pack [0xfe, 0x03]), (stateAt + 0x14, B.pack [held]), (stateAt + 0x18, B.pack [released]), (0x169964c, words32le [1, 1])]
      | (claims, held, released) <- [(0x21, 0, 0), (0x42, 0, 0), (0x7f, 0x01, 0), (0x7f, 0x02, 0), (0x7f, 0x08, 0), (0x7f, 0x10, 0), (0x7f, 0x20, 0x20), (0x7f, 0x20, 0)] ]
    -- The selection record applied to every scan (0xeef444).
    callbacks = [(0x169b950, word 1) : (0x1699cf8, B.concat (map half (take 63 (draws seed)))) : scans running 3 | (seed, running) <- [(71, 1), (1009, 3)]]
    alternative = [(controller + 0xad4, word 1) : more | more <- [scans 1 3, scans 2 1, [(controller + 0x4, word 1), blocks, flag stateAt 0x06]]]
    radial =
      [ scans 1 claimed ++ [(0x169953c + 0x38, word mode), (0x1699584 + 0xc0, word option), (0x1699688, words32le [tracking, option]), (0x1699584 + 0x90, word (option + 2))]
      | (option, tracking, claimed, mode) <- [(1, 0, 3, 1), (3, 1, 1, 1), (6, 0, 2, 1), (7, 0, 3, 1), (49, 0, 3, 0), (2, 1, 3, 0)] ]

-- | A started controller with no operation running, and one whose first scan operation runs.
unstarted :: B.ByteString -> [B.ByteString]
unstarted state = [idle, foldl' (\bytes (at, new) -> putAt (at - stateAt) new bytes) idle [(controller + 0x100, word 1), (0x169964c, words32le [1, 1, 1, 1, 0, 1]), (stateAt + 0xc, B.pack [0xff, 0x03])]]
  where
    controller = 0x1698a50
    idle = foldl' (\bytes (at, new) -> putAt (at - stateAt) new bytes) state
      ([(controller + at, word 0) | at <- [0x4, 0x100, 0x300, 0x500, 0x6b8, 0x7a4, 0x84c, 0xac4]] ++ [(controller, word 3), (stateAt, B.replicate 0x1c 0), (0x169964c, B.replicate 60 0)])

-- | A request for the third operation: its parts, whether payloads are claimed, the records it hands over, and drawn records.
request :: Word32 -> Word32 -> Word32 -> Word32 -> Word32 -> [Word32] -> B.ByteString
request completion parts payloads present tracked numbers =
  words32le [parts, payloads, present, tracked, completion, 0, 0, 0] <> compact <> B.replicate 2 0 <> extended <> rectangles <> fixed
  where
    (forCompact, more) = splitAt 5 numbers
    (forExtended, more') = splitAt 20 more
    (forRectangles, forFixed) = splitAt 9 more'
    within low high draw = low + draw `mod` (high - low + 1)
    halves = B.concat . map half
    compact = halves (zipWith id [within 1 100, within 1 100, within 1 20, within 0 100, within 0 100] forCompact)
    extended = case forExtended of
      [kind, high, wide, bands, limit, row, column, top, left, height, width, direction, follows, second, gain, gain', selector, first, centre, centre'] ->
        words32le [kind `mod` 7] <> halves [within 1 100 high, within 1 100 wide, within 1 20 bands, limit `mod` 1700 - 300, within 0 100 row, within 0 100 column]
          <> words32le [centre `mod` 3264, centre' `mod` 4896, top `mod` 3264, left `mod` 4896, within 1 2000 width, within 1 2000 height, direction `mod` 5, follows `mod` 3, second `mod` 2, gain `mod` 2, gain' `mod` 2, selector `mod` 9, first `mod` 256]
      _ -> B.empty
    rectangles = case forRectangles of
      [kind, high, wide, bands, row, column, gain, gain', _] ->
        words32le [kind `mod` 7] <> halves [within 1 100 high, within 1 100 wide, within 1 20 bands, within 0 100 row, within 0 100 column, 0] <> words32le [gain `mod` 2, gain' `mod` 2]
      _ -> B.empty
    fixed = words32le (take 41 (zipWith id ((`mod` 13) : cycle [(`mod` 3264), (`mod` 4896), within 1 3000, within 1 3000]) forFixed))

-- | A request for the raw frame with crop mode `mode`. Stock divides by the first of the two block bytes.
rawRequest :: Word32 -> Word32 -> [Word32] -> B.ByteString
rawRequest completion mode numbers = case numbers of
  first : second : top : left : lines' : samples : stride : format : scale : kind : rest : _ ->
    words32le [mode, 0, 0, 0, completion, 0, 0, 0] <> B.replicate 12 0
      <> words32le [0x50000000 + first `mod` 0x1000000, 0x51000000 + second `mod` 0x1000000, top `mod` 3264, left `mod` 4896, lines' `mod` 3264 + 1, samples `mod` 4896 + 1, 0x1000 + stride `mod` 0x2000, rest, rest `shiftR` 3]
      <> B.pack [fromIntegral (kind `mod` 5) + 1, fromIntegral (rest `mod` 4), 0, 0] <> words32le [format `mod` 3, scale `mod` 4, kind `mod` 256, 1]
  _ -> B.empty

putAt :: Word32 -> B.ByteString -> B.ByteString -> B.ByteString
putAt at new bytes = B.take (fromIntegral at) bytes <> new <> B.drop (fromIntegral at + B.length new) bytes

word :: Word32 -> B.ByteString
word value = words32le [value]

half :: Word32 -> B.ByteString
half = B.take 2 . word

draws :: Word32 -> [Word32]
draws = map (`shiftR` 7) . drop 1 . iterate (\seed -> let a = seed `xor` (seed `shiftL` 13); b = a `xor` (a `shiftR` 17) in b `xor` (b `shiftL` 5))

-- | A field of a settings record: its offset and its value for a drawn number.
type Field = (Word32, Word32 -> B.ByteString)

oneOf :: [a] -> Word32 -> a
oneOf values draw = values !! (fromIntegral draw `mod` length values)

parameterFields :: [Field]
parameterFields =
  [ (0x00, word . (`mod` 36)), (0x04, half . level), (0x06, half . level), (0x08, word . (`mod` 64)), (0x0c, word . (`mod` 36))
  , (0x10, \d -> words32le (oneOf [[0, 0, 0], [1, 100, 100], [1, 70, 60], [1, 50, 100], [2, 33, 80]] d)), (0x1c, half . subtract 30 . (`mod` 61))
  , (0x1e, \d -> B.concat (map half (oneOf [[4, 3], [3, 2], [16, 9], [1, 1], [3, 4]] d))), (0x24, word . (`mod` 3)), (0x28, \d -> half (level d) <> half (level (d `shiftR` 5)))
  , (0x30, \d -> word (d `mod` 200) <> word (d `mod` 77)), (0x38, word . (`mod` 5)), (0x3c, word . (`mod` 0x10000)), (0x40, word . (`mod` 0x10000)), (0x44, B.take 1 . word) ]
  where
    level draw = draw `mod` 1700 - 300

statusFields :: [Field]
statusFields =
  [ (at, word . (`mod` most)) | (at, most) <- [(0x0c, 5), (0x10, 12), (0x14, 3), (0x18, 7), (0x48, 40), (0x54, 4), (0x5c, 6), (0x60, 40), (0x64, 6), (0x68, 8), (0x6c, 8), (0x8c, 2), (0x90, 30), (0x94, 36), (0x98, 2), (0x9c, 60), (0xa4, 4), (0xa8, 6), (0xb0, 3), (0xb4, 3), (0xb8, 3), (0xbc, 4), (0xc0, 9)] ]
  ++ [ (0x00, \d -> words32le (oneOf [[0, 0, 0], [1, 100, 100], [1, 70, 60]] d)), (0x1c, \d -> words32le (oneOf [[480, 640], [1080, 1920], [720, 1280], [2160, 3840]] d))
     , (0x2c, \d -> words32le [d `mod` 4, d `mod` 7, d `mod` 5, d `mod` 3]), (0x3c, \d -> half (0x80 + d `mod` 0x300) <> half (0x100) <> half (0x80 + d `mod` 0x3ff))
     , (0x70, B.take 1 . word), (0xa2, half . (`mod` 0x1000)), (0xc4, half . (`mod` 0x400)) ]

-- | Changes one to three fields of each record in turn.
drawn :: Word32 -> Int -> B.ByteString -> [Step]
drawn seed count state = go count (draws seed) (recordOf Parameters state) (recordOf Status state)
  where
    go 0 _ _ _ = []
    go left (kind : fields : numbers) parameters status
      | even kind = let next = change parameterFields parameters in Step Parameters 0 next : go (left - 1) rest next status
      | otherwise = let next = change statusFields status in Step Status 0 next : go (left - 1) rest parameters next
      where
        amount = 1 + fromIntegral fields `mod` 3
        (used, rest) = splitAt (2 * amount) numbers
        change known record = foldl' (\bytes (which, value) -> let (at, field) = oneOf known which in putAt at (field value) bytes) record (pairs used)
    go _ _ _ _ = []
    pairs (a : b : more) = (a, b) : pairs more
    pairs _ = []

chunks :: Int -> [a] -> [[a]]
chunks size list = case splitAt size list of
  (_, []) -> [list | not (null list)]
  (one, rest) -> one : chunks size rest

encodeStep :: Step -> B.ByteString
encodeStep step = words32le [entryOf (stepSettings step), stepRefused step] <> B.take (fromIntegral recordBytes) (stepRecord step <> B.replicate (fromIntegral recordBytes) 0)
  where
    entryOf settings = case settings of
      SetService -> 1
      Parameters -> 0xed8b2c
      Status -> 0xed8b6c
      Third Start -> 0xed9f54
      Third Update -> 0xeda1f4
      Third StopAfterFrame -> 0xeda3c8
      Third StopNow -> 0xeda448
      Third CompleteFrame -> 0xedb25c
      Primary Start -> 0xedb630
      Primary CompleteFrame -> 0xed84cc
      Primary _ -> 0xed8d20
      Live entry -> liveEntry entry
      Controller BeginFrame -> 0xed8634
      Controller Initialize -> 0xed87b0
      Controller Open -> 0xed8a38
      Controller Close -> 0xed8a98
      Controller StartController -> 0xedbcf0
      Controller StopController -> 0xedbaf4
      Controller Terminate -> 0xed89b0

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  [runner, bootPath, probePath, recordingPath, faultArgument, output] -> do
    exists <- doesPathExist output
    unless (not exists) (fail "output exists")
    createDirectoryIfMissing True output
    hSetBuffering stdout LineBuffering
    boot <- B.readFile bootPath
    probeBytes <- B.readFile probePath
    probe <- either fail pure (E.parseElf probeBytes)
    stockReached <- newIORef S.empty
    (samples, calls) <- eitherDecodeFileStrict recordingPath >>= either fail pure >>= either fail pure . recording
    [entry, reportAt, stateTop, delivery, rawDelivery, ended, endedPlain, displayed, facesFound, cancelled] <- mapM (symbol probe) ["xm1_compare", "XM1_REPORT", "probe_state_end", "xm1_record_delivery", "xm1_record_raw_delivery", "xm1_record_ended", "xm1_record_ended_plain", "xm1_record_display", "xm1_record_faces", "xm1_record_cancelled"]
    recorders <- forM (bytewise : outgoing) $ \(at, name) -> (,) at <$> symbol probe name
    (ramAt, ram) <- maybe (fail "no RAM in the sample full") pure (M.lookup ("full", 0) samples)
    (configurationAt, configured) <- maybe (fail "no configuration in the sample live") pure (M.lookup ("live", 0) samples)
    unless (configurationAt == configuration) (fail "the configuration lies elsewhere")
    -- One `!` takes every variation of the configuration, each further one leaves out the first of those left.
    let (faultText, marks) = (filter (/= '!') faultArgument, length (filter (== '!') faultArgument))
        varied = marks > 0
        -- This body's five level curves hold the same factors, its aperture limits are all 0, and it has no record channel,
        -- no quad gains, no callback selection, no records for the payloads and only one set of fixed windows.
        variations = drop (marks - 1)
          [ (0x21b0, curves), (39104, B.pack [0x0d]), (7653, B.pack [1, 2, 3]), (37633, B.pack [1, 2, 3]), (192, B.pack [0x40]), (0x403eaf, B.pack [1])
          , (0x3e3a50, B.pack [0x5a, 0xa5, 0x3c, 0xc3, 0x0f, 0xf0, 0x99, 0x66]), (0x3e3a00, B.pack [1 .. 14]), (0x3e0009, B.pack [1]), (0x3e3a52, B.pack [1]), (0x3e0f82, B.pack [9])
          , (10109, B.concat (map half [3, 5, 2, 7, 1, 4, 6])) ]
        curves = B.concat [half (90 + 9 * curve + 3 * knot) | curve <- [0 .. 4], knot <- [0 .. 17]]
        stock = B.take 0xff0000 (B.drop (fromIntegral base) boot)
        withConfiguration = stock <> B.replicate (fromIntegral (configuration - base) - B.length stock) 0 <> (if varied then foldl' (\bytes (at, new) -> putAt at new bytes) configured variations else configured)
        image = foldl' (\bytes (at, to) -> putAt (at - base) (word (branch at to)) bytes) trapped recorders
        branch at to = 0xea000000 .|. ((to - at - 8) `shiftR` 2 .&. 0xffffff)
        trapped = foldl' (\bytes (_, Extent low high) -> putAt (low - base) (words32le (replicate (fromIntegral ((high - low) `div` 4)) 0xe7f000f0)) bytes) withConfiguration small
        -- The runner takes at most 512 functions, so recorded calls close together share one, with undefined instructions between them.
        small = [("record-" ++ hex low, Extent low high) | (low, high) <- foldr join [] (sort [at | (at, _) <- bytewise : outgoing, and [at < low || at >= high | (_, Extent low high) <- stockCode]])]
        join at ((low, high) : rest) | low - at < 0x400, and [end <= at || start >= low | (_, Extent start end) <- stockCode] = (at, high) : rest
        join at rest = (at, at + 8) : rest
        code elf = Code
          { codeImageBase = base
          , codeExtents = [("probe", probeExtent elf)]
          , codeStockFunctions = []
          , codeRetained = stockCode ++ configurationParts ++ small
          , codeRetainedFunctions = [(low, high - low) | (_, Extent low high) <- stockCode ++ small] }
        same name at bytes = DataRegion name at bytes bytes
        fixed = [same name at (slice (at - ramAt) size ram) | (name, at, size) <- ramRegions]
          ++ [same "scan-table" 0x1467a80 (slice (0x1467a80 - base) 0x80 boot), same "configuration-pointer" 0x96ca50 (word configuration), same "load-test-state" 0x9134f8 (word 0), same "level-grids" gridsAt (B.concat levelGrids), same "geometry-service" 0x41717764 (B.replicate 0xd8 0), same "report" probeState (B.replicate (fromIntegral (stateTop - probeState)) 0)]
        -- Stock's 0x1006360 reads the mode from the exposure task's state.
        moded trial region
          | dataName region == "levels-state", mode : _ <- [B.take 4 (stepRecord step) | step <- trialSteps trial, stepSettings step == Parameters] ++ [slice parametersOffset 4 (trialState trial)] =
              same "levels-state" (dataAddress region) (putAt (0x16f8558 - dataAddress region) mode (dataInitial region))
          | otherwise = region
        scenario trial = Scenario (trialName trial) entry
          (same "state" stateAt (trialState trial) : same "steps" stepsAt (B.concat (map encodeStep (trialSteps trial))) : [same "low-memory" 0 (words32le (take 64 (draws 97))) | "asks-summary" `isPrefixOf` trialName trial] ++ map (moded trial) fixed)
          [Call entry [stepsAt, fromIntegral (length (trialSteps trial))] [] True] [] [] Nothing
        finding observed
          | observationRunnerStatus observed /= "returned" = Stopped (observationRunnerStatus observed ++ " " ++ show (observationRegisters observed))
          | otherwise = case wordsOf (B.drop (fromIntegral (reportAt - probeState)) (memory probeState observed)) of
              steps : different : out : step : place : stock' : owned' : refused : effects -> Found steps different out refused [step, place, stock', owned'] (memory stateAt observed) (take (min 64 (fromIntegral steps)) effects)
              _ -> Stopped "short report"
        run label elf some = concat <$> mapM (batch label elf) (chunks 10 some)
        batch label elf some = do
          createDirectoryIfMissing True (output </> label)
          observed <- runRoleWithin (Limits 4000000 10000) runner (output </> label) (code elf) image (Owned "owned" elf) (map scenario some)
          unless (all (not . null . observationRunnerStatus) observed) (fail (label ++ ": the runner refused a case, see its report"))
          found <- mapM (evaluate . settled . finding) observed
          took <- forM some $ \trial -> if label == "fault" then pure S.empty else do
            passed <- eitherDecodeFileStrict (output </> label </> "owned" </> (trialName trial ++ "-owned.report.json")) >>= either fail pure >>= either fail pure . effective
            modifyIORef' stockReached (\seen -> foldl' (flip S.insert) seen [at | at <- passed, at >= unitStart, at < unitEnd, at `S.notMember` seen])
            evaluate (S.fromDistinctAscList (S.toAscList (S.intersection owned (S.fromList passed))))
          removeDirectoryRecursive (output </> label)
          pure (zip found took)
        settled found = case found of
          Found {foundFirst = first, foundEffects = effects} -> sum first `seq` sum effects `seq` found
          Stopped status -> length status `seq` found
        owned = S.fromList (map fst (ownedWords probe))
        distinct = nubBy (\a b -> recordedSettings a == recordedSettings b && recordedBefore a == recordedBefore b && recordedAfter a == recordedAfter b) calls
        operations state = slice (0x169964c - stateAt) 60 state
        changing = [call | call <- distinct, recordedBefore call /= recordedAfter call]
        starts = nubBy (\a b -> operations a == operations b && slice parametersOffset 4 a == slice parametersOffset 4 b) (map recordedBefore (changing ++ distinct) ++ map recordedAfter changing)
        replay = [Trial ("call-" ++ show index) (recordedBefore call) [Step (recordedSettings call) 0 (taken call)] | (index, call) <- zip [0 :: Int ..] distinct]
        modeSteps state = [step | mode <- [0 .. 35], step <- [Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), Step Status 0 (putAt 0x8c (word 1) (putAt 0x94 (word mode) (recordOf Status state)))]]
        named kind start index = kind ++ "-" ++ show (start :: Int) ++ "-" ++ show (index :: Int)
        modes = [Trial (named "modes" start index) state steps | (start, state) <- zip [0 ..] starts, (index, steps) <- zip [0 ..] (chunks 8 (modeSteps state))]
        derived = [Trial ("derived-" ++ show (start :: Int) ++ "-" ++ label ++ "-" ++ show (index :: Int)) state steps
          | (start, recorded) <- zip [0 ..] (take 3 starts), (label, state) <- variants recorded
          , (index, steps) <- zip [0 ..] (chunks 8 (modeSteps state ++ drawn (fromIntegral start * 104729 + 3) 40 state))]
        settings = [Trial (named "drawn" start index) state steps | (start, state) <- zip [0 ..] starts, (index, steps) <- zip [0 ..] (chunks 8 (drawn (fromIntegral start * 7919 + 1) 120 state))]
        refusals = [Trial (named "refused" start index) (recordedBefore call) [Step (recordedSettings call) (fromIntegral index) (taken call)]
          | (start, call) <- zip [0 ..] changing, index <- [1 .. 6]]
        limits = [Trial (named "limits" start (fromIntegral mode)) state
            [step | (limit, triplet) <- [(negate 200, 0x100), (100, 0x140), (450, 0xc0), (900, 0x1c0), (1300, 0x90), (1700, 0x120)], step <- [Step Parameters 0 (putAt 0 (word mode) (putAt 4 (half limit <> half limit) (recordOf Parameters state))), Step Status 0 (putAt 0x3c (half triplet <> half 0x100 <> half (0x240 - triplet)) (recordOf Status state))]]
          | (start, state) <- zip [0 ..] (take 2 starts), mode <- [0 .. 35 :: Word32]]
        third action = Step (Third action) 0 B.empty
        frames count = replicate count (third CompleteFrame)
        asked action refused parts payloads present tracked = Step (Third action) refused . request delivery parts payloads present tracked
        channel =
          [ Trial ("channel-" ++ show (start :: Int) ++ "-" ++ show (beside :: Int) ++ "-" ++ show mode) state
              ([Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), asked Start 0 parts (mode `mod` 2) 15 0 numbers] ++ frames 6
                ++ [asked Update 0 0 0 (mode `mod` 16) (mode `div` 2 `mod` 2) (drop 80 numbers), third CompleteFrame] ++ closing)
          | (start, recorded) <- zip [0 ..] (take 3 starts), (beside, state) <- zip [0 ..] (unstarted recorded), mode <- [0 .. 35]
          , let numbers = draws (fromIntegral start * 6007 + mode * 97 + 11)
                parts = oneOf [0xff, 0x02, 0x01, 0x03, 0x1c, 0x23, 0x7f, 0x81, 0x40, 0x1e, 0x80] (mode + fromIntegral start * 5 + fromIntegral beside * 3)
                closing = if even (mode + fromIntegral beside) then [third StopAfterFrame, third StopAfterFrame, third CompleteFrame, third CompleteFrame] else [third StopNow, third StopNow, third CompleteFrame] ]
        channelRefusals =
          [ Trial ("channel-refused-" ++ show (beside :: Int) ++ "-" ++ show refused) state [asked Start refused 0xff 1 15 0 numbers, asked Start 0 0xff 1 15 0 numbers, asked Update refused 0 0 15 1 numbers, third CompleteFrame, Step (Third StopNow) (refused `mod` 6) B.empty]
          | (beside, state) <- zip [0 ..] (concatMap unstarted (take 1 starts)), refused <- [1 .. 16], let numbers = draws (refused + 5) ]
        closed = [Trial ("channel-closed-" ++ show at ++ "-" ++ show value ++ "-" ++ show parts) (putAt (at - stateAt) (word value) state) (asked Start 0 parts 0 15 0 numbers : asked Update 0 0 0 15 0 numbers : map third [StopAfterFrame, StopNow, CompleteFrame])
          | state <- concatMap (take 1 . unstarted) (take 1 starts), let numbers = draws 77
          , (at, value, parts) <- [(0x1698a50, 2, 0xff), (0x169953c, 36, 0xff), (0x1698a50 + 0xac4, 1, 0xff), (0x1698a50 + 0x500, 4, 0xff), (0x1698a50 + 0x500, 3, 0xff), (0x1698a50 + 0x84c, 1, 0xff), (0x1698a50 + 0x84c, 0, 0)]]
        shot action = Step (Primary action) 0 B.empty
        started refused mode = Step (Primary Start) refused . rawRequest rawDelivery mode
        raw =
          [ Trial ("raw-" ++ show (start :: Int) ++ "-" ++ show (beside :: Int) ++ "-" ++ show mode) state
              ([Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), started 0 (mode `mod` 6) numbers] ++ replicate 3 (shot CompleteFrame)
                ++ [shot StopAfterFrame, shot StopAfterFrame, shot CompleteFrame, shot CompleteFrame, started 0 ((mode + 1) `mod` 6) (drop 11 numbers), shot CompleteFrame])
          | (start, recorded) <- zip [0 ..] (take 4 starts), (beside, state) <- zip [0 ..] (unstarted recorded), mode <- [0 .. 35], let numbers = draws (fromIntegral start * 3001 + mode * 53 + 29) ]
        rawBesideThird =
          [ Trial ("raw-third-" ++ show mode) state [asked Start 0 0xff 1 15 0 numbers, started 0 mode numbers, shot CompleteFrame, third CompleteFrame, third StopAfterFrame, shot StopAfterFrame, shot CompleteFrame, third CompleteFrame]
          | state <- take 1 (concatMap unstarted (take 1 starts)), mode <- [0 .. 5], let numbers = draws (mode + 401) ]
        rawRefusals =
          [ Trial ("raw-refused-" ++ show refused) state [started refused (refused `mod` 6) numbers, shot CompleteFrame, shot StopAfterFrame, Step (Primary CompleteFrame) refused B.empty]
          | state <- take 1 (concatMap unstarted (take 1 starts)), refused <- [1 .. 8], let numbers = draws (refused + 601) ]
        rawClosed = [Trial ("raw-closed-" ++ show at ++ "-" ++ show value) (putAt (at - stateAt) (word value) state) [shot CompleteFrame, started 0 1 (draws 71), shot StopAfterFrame, shot CompleteFrame]
          | state <- take 1 (concatMap unstarted (take 1 starts)), (at, value) <- [(0x1698a50, 2), (0x169953c, 36), (0x1698a54, 2), (0x1698a54, 3), (0x1698a54, 4), (0x1698a54, 5), (0x1698a50 + 0xfc, 0)]]
        switched action = Step (Controller action) 0 B.empty
        patched = foldl' (\bytes (at, new) -> putAt (at - stateAt) new bytes)
        operationsAt = [(0x4, 0x8, rawDelivery), (0x100, 0x104, ended), (0x300, 0x304, ended), (0x500, 0x504, delivery), (0x6b8, 0x6bc, ended), (0x7a4, 0x7a8, endedPlain)]
        -- Each bit of the number lets one operation run. The statistics channel runs with the third and the fifth.
        running number state = patched state (concat
          [ [(0x1698a50 + at, word 1), (0x1698a50 + completed, word completion)] | (bit, (at, completed, completion)) <- zip [0 :: Int ..] operationsAt, number `shiftR` bit .&. 1 == (1 :: Word32)]
          ++ [(0x1698a50 + 0x84c, word 1) | number .&. 0x18 /= 0] ++ [(0x1698a50 + 0x2fc, word 0x300) | number .&. 2 /= 0]
          ++ [(stateAt + 0xc, B.pack [0xff, 0x07]), (stateAt + 0x10, B.pack [0xdf, 0x07]), (0x169964c, words32le (replicate 15 1)), (0x1698a50 + 0xab4, words32le [0x31, if odd number then 0x32 else 0])])
        frame =
          [ Trial ("frame-" ++ show number ++ "-" ++ show target ++ "-" ++ show kept) (patched (running number state) [(0x1698a50 + 0xa98, words32le [kept, target]), (0x1698a50 + 0x774, words32le [kept, target])]) (replicate 5 (switched BeginFrame))
          | state <- take 1 (concatMap unstarted (take 1 starts)), number <- [0, 8, 16, 24, 63], target <- [0, 1, 2], kept <- [0, 1, 2] ]
        switches =
          [ Trial ("switch-stop-" ++ show (start :: Int) ++ "-" ++ show number ++ "-" ++ show refused) (running number state)
              ([Step (Controller StopController) refused B.empty] ++ map switched [StopController, Close, Close, Terminate, Terminate, Initialize, StartController, Open, Open, StartController, BeginFrame, StartController, Close, StopController])
          | (start, state) <- zip [0 ..] (concatMap (take 1 . unstarted) (take 2 starts)), (number, refused) <- [(number, 0) | number <- [0 .. 63]] ++ [(number, refused) | number <- [63, 56, 7], refused <- [1 .. 14]] ]
        switchRefusals = [Trial ("switch-start-" ++ show lifecycle ++ "-" ++ show refused) (patched state [(0x1698a50, word lifecycle)]) (Step (Controller StartController) refused B.empty : map switched [StartController, Open, Close, StopController, Terminate])
          | state <- take 1 (concatMap unstarted (take 1 starts)), lifecycle <- [0 .. 4], refused <- [0, 1]]
        live which refused parts pictures = Step (Live which) refused (words32le ([parts, 0, 0, 0, displayed] ++ pictures ++ [0]))
        pictureBuffers :: Word32 -> Word32 -> [Word32]
        pictureBuffers which seed = [if which .&. 1 /= 0 then 0x48000005 + seed * 0x2010 else 0, if which .&. 2 /= 0 then 0xc9000000 + seed * 0x1000 else 0]
        picturesDone which = [live FirstPicture 0 0 [0, 0] | which .&. 1 /= 0] ++ [live SecondPicture 0 0 [0, 0] | which .&. 2 /= 0]
        -- The record of the live picture lies where the third operation's extended record does.
        placed numbers = Step (Live PlacePicture) 0 (B.replicate 0x2c 0 <> case numbers of
          buffer : lines' : samples' : hidden : shown : place : mirrored : first : _ ->
            words32le [0x5f000000 + buffer `mod` 0x2000000, 1 + lines' `mod` 1100, 2 + samples' `mod` 2000] <> B.concat (map half [hidden `mod` 200, hidden `shiftR` 8 `mod` 200, hidden `shiftR` 4 `mod` 200, hidden `shiftR` 12 `mod` 200])
              <> words32le [300 + shown `mod` 1700, 300 + shown `shiftR` 9 `mod` 1700, place `mod` 300, place `shiftR` 9 `mod` 300, mirrored .&. 1, mirrored `shiftR` 1 .&. 1, mirrored `shiftR` 2 .&. 1, 0] <> half (first `mod` 1200) <> half 0
          _ -> B.empty)
        display =
          [ Trial ("display-" ++ show (start :: Int) ++ "-" ++ show (beside :: Int) ++ "-" ++ show mode) state
              ([Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), live StartDisplay 0 0 (pictureBuffers which mode)] ++ picturesDone which
                ++ [live ArmTracking 0 (mode `mod` 2) [0, 0], switched BeginFrame, live ChangeDisplay 0 0 (pictureBuffers which (mode + 40))] ++ picturesDone which ++ [live SecondScanSize 0 0 [0, 0]] ++ closing)
          | (start, recorded) <- zip [0 ..] (take 3 starts), (beside, state) <- zip [0 ..] (concatMap (\each -> [each, patched each [(0x1698a50 + 0x300, word 1), (0x169964c, words32le [1, 1, 1, 1, 0, 1]), (stateAt + 0xc, B.pack [0xff, 0x03])]]) (take 1 (unstarted recorded))), mode <- [0 .. 35]
          , let which = 1 + (mode + fromIntegral start) `mod` 3
                closing = case mode `mod` 3 of
                  0 -> [live StopDisplay 0 0 [0, 0], live StopDisplay 0 0 [0, 0]] ++ picturesDone which
                  1 -> [live StopDisplayAfterFrame 0 0 [0, 0], live StopDisplayAfterFrame 0 0 [0, 0], live ChangeDisplay 0 0 (pictureBuffers which 7)] ++ picturesDone which ++ picturesDone which
                  _ -> [switched StopController, live StartDisplay 0 0 (pictureBuffers 3 1)] ]
        displayRefusals =
          [ Trial ("display-refused-" ++ show which ++ "-" ++ show refused) state ([live StartDisplay refused 0 (pictureBuffers which refused), live StartDisplay 0 0 (pictureBuffers which 9), live ChangeDisplay 1 0 (pictureBuffers which 3), live StopDisplay (refused `mod` 5) 0 [0, 0]])
          | state <- take 1 (concatMap unstarted (take 1 starts)), which <- [1, 2, 3 :: Word32], refused <- [1 .. 18] ]
        displayClosed = [Trial ("display-closed-" ++ show at ++ "-" ++ show value) (putAt (at - stateAt) (word value) state) [live ChangeDisplay 0 0 (pictureBuffers 3 2), live StartDisplay 0 0 (pictureBuffers 3 1), live StopDisplayAfterFrame 0 0 [0, 0], live FirstPicture 0 0 [0, 0], live StopDisplay 0 0 [0, 0]]
          | state <- take 1 (concatMap unstarted (take 1 starts)), (at, value) <- [(0x1698a50, 2), (0x169953c, 36), (0x1698a50 + 0xabc, 1), (0x1698a50 + 0x100, 1), (0x1698a50 + 0x100, 3), (0x1698a50 + 0x100, 4)]]
        picturePlaces = [Trial ("picture-" ++ show index) (patched state [(0x1699584 + 0x50, word (index `mod` 5))]) (map (placed . (`drop` draws (index * 31 + 5))) [0, 8 .. 48] ++ [live ShowPicture 0 0 [0, 0], live ShowPicture 0 1 [0, 0], Step (Live SetSelection) 0 (B.pack (map fromIntegral (take 300 (draws (index + 9)))))])
          | state <- take 1 (concatMap unstarted (take 1 starts)), index <- [0 .. 39]]
        watches = [Trial ("picture-watch-" ++ show first ++ "-" ++ show second) state [live ForgetDisplay 0 0 [0, 0], live WatchDisplay 0 0 [0, 0], live WatchDisplay first 0x102f000 [0, 0], live WatchDisplay 0 0x1031000 [0, 0], live ForgetDisplay second 0 [0, 0], live WatchDisplay 0 0x1033000 [0, 0], live ForgetDisplay 0 0 [0, 0], live ForgetDisplay 0 0 [0, 0]]
          | state <- take 1 (concatMap unstarted (take 1 starts)), first <- [0, 1], second <- [0, 1]]
        faceStep which refused parts payloads mode adjustment completion buffer = Step (Live which) refused
          (words32le [parts, payloads, mode, adjustment, completion, buffer, 0, 0] <> B.replicate 12 0 <> words32le [640, 480, oneOf [10000, 8000, 5000] parts, oneOf [10000, 7500] mode])
        service phase counter dark found scaled contrast darkness = Step SetService 0
          (foldl' (\bytes (at, new) -> putAt at new bytes) (B.replicate (fromIntegral recordBytes) 0)
            [ (0, word phase), (0x2c, words32le [10000, 10000]), (0x38, words32le [10000, 10000]), (0xc0, B.concat (map half [found, 0xffff, 0xffff, scaled, 0xffff]))
            , (0xcc, word darkness), (0xd0, half counter <> half contrast), (0xd4, word dark) ])
        faces =
          [ Trial ("faces-" ++ show index) (patched state [(0x169b938, word (index `mod` 2))])
              [ service (if index `mod` 16 == 15 then index `div` 16 `mod` 5 else 1) (pick 1 [0, 4, 5, 6]) (pick 2 [0, 1]) (pick 3 [0, 0, 1, 0xffff]) (pick 4 [0, 2, 0xffff]) (pick 5 [0, 350, 900, 2500, 0x8000]) (pick 6 [0, 1, 2, 3])
              , faceStep SetLevelGrid 0 0 0 0 0 0 (if index `mod` 13 == 12 then 0 else gridsAt + 512 * (index `mod` 12))
              , faceStep SetLightLevel 0 (pick 7 [0xffce, 0, 149, 150, 151, 299, 300, 400]) 0 0 0 0 0
              , faceStep ArmFaceSearch 0 source (pick 8 [100, 50, 220, 0]) 0 0 (if index `mod` 11 == 10 then 0 else facesFound) 0
              , asking 0 kind, faceStep CompleteFaceSearch (answeredAreas + pick 9 [0, 0, 1, 3, 10, 11]) (pick 10 [0, 1, 2]) 0 0 0 0 0
              , asking 0 kind, faceStep CompleteFaceSearch (answeredAreas + pick 11 [0, 1, 0xff]) 0 0 0 0 0 0
              , asking 0 (kind + 1), faceStep StillSearchLevels 0 (kinds kind) (pick 12 [0, 0, 1]) mode adjustment 0 0
              , faceStep CancelFaceSearch 0 0 0 0 0 cancelled 0, faceStep CompleteCancel 0 0 0 0 0 0 0, faceStep CompleteCancel 0 0 0 0 0 0 0
              , faceStep ArmFaceSearch 0 4 100 0 0 facesFound 0, faceStep CancelFaceSearch 0 0 0 0 0 (pick 13 [cancelled, 0]) 0
              , faceStep ArmFaceSearch 0 4 100 0 0 facesFound 0, asking 0 kind, faceStep CompleteFaceSearch (answeredAreas + 1) 0 0 0 0 0 0, faceStep CancelFaceSearch 0 0 0 0 0 cancelled 0, faceStep CancelFaceSearch 0 0 0 0 0 cancelled 0 ]
          | state <- take 1 (concatMap unstarted (take 1 starts)), index <- [0 .. 287 :: Word32]
          , let numbers = draws (index * 211 + 17)
                pick at values = oneOf values (numbers !! at)
                source = pick 14 [0, 0, 0, 3, 4, 3, 1, 5]
                kind = index `div` 2
                kinds at = oneOf [0, 47, 51, 52, 1, 3] at
                mode = index `mod` 36
                adjustment = index `div` 3 `mod` 16
                asking refused which = faceStep SearchFaces refused (kinds which) (pick 15 [0, 0, 1]) mode adjustment 0 (0x50000000 + index * 0x1000) ]
        question which refused parts payloads present = Step (Live which) refused (words32le [parts, payloads, present, 0, 0, 0, 0, 0])
        windowScale profile area = Step (Live WindowScale) 0 (words32le ([profile] ++ area ++ [0, 0, 0, 0]))
        -- The area's middle word is not read. The recording's record kind is 0; stock's slot also asks for 7.
        profileQuestions =
          [ Trial ("asks-profile-" ++ show part ++ "-" ++ show kind ++ "-" ++ show mode) (patched state [(0x1699584 + 0x9c, word kind)]) (Step Parameters 0 (putAt 0 (word current) (recordOf Parameters state)) : steps)
          | state <- take 1 starts, kind <- [0, 7], mode <- [0 .. 35], first : second : third' : _ <- [draws (mode * 41 + kind + 3)]
          , let current = (mode * 5 + kind) `mod` 36
          , (part, steps) <- zip [0 :: Int ..]
              [ [windowScale mode [100, 77, 100], windowScale mode [first `mod` 200, second, third' `mod` 200], windowScale mode [0, 0, 0], question QuadSelection 0 mode 100 0, question QuadSelection 0 mode 1200 0]
              , [question EnabledQuad 0 mode limit 0 | varied, limit <- [0, 100, 450, 900, 1700, 0xff38]]
              , [question RecordDecade 0 (mode `mod` 4) second' 0 | second' <- [0, 1, 2, 4]] ++ [question RecordMode 0 (mode `mod` 12) 0 0 | varied]
              , [question LevelPairFor 0 which level 0 | which <- [0, 1, 2, 3], level <- [mode `mod` 8, (mode + 3) `mod` 8]] ] ]
        -- Every processing option with the kinds beside it, while a scan runs and takes them.
        kinds' =
          [ Trial ("kinds-" ++ show option ++ "-" ++ show mode) state
              [Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), Step Status 0 (status option), Step Status 0 (status (option + 1))]
          | state <- take 1 (drop 1 (concatMap unstarted (take 1 starts))), option <- [0 .. 57], mode <- [1, 12]
          , let status at = foldl' (\bytes (field, new) -> putAt field new bytes) (recordOf Status state)
                  [ (0x0c, word (if at `mod` 7 == 6 then at `mod` 3 else 0)), (0x10, word at), (0x18, word (at `mod` 6)), (0x5c, word (at `mod` 14)), (0xa8, word (at `mod` 16)), (0xc4, half (4 * (at `mod` 2))) ] ]
        services =
          [ Trial ("service-" ++ show running' ++ "-" ++ show refused) state
              [ faceService running', question ResetFaces refused 0 0 0, faceService running', question ShutDownFaces refused 0 0 0, question ShutDownFaces 0 0 0 0, question ResetFaces 0 0 0 0 ]
          | state <- take 1 starts, running' <- [0 .. 3], refused <- [0, 1] ]
          ++ [ Trial ("service-start-" ++ show running' ++ "-" ++ show refused) state
                 (concat [ [faceService running', startOf which refused mode selection kind] | which <- [StartGeometry, StartFaces], (mode, selection, kind) <- [(0, 0, 50), (1, 6, 51), (2, 3, 52)] ])
             | state <- take 1 starts, running' <- [0, 1], refused <- [0, 1] ]
          ++ [ Trial ("scanned-stop-" ++ show (index :: Int) ++ "-" ++ show which ++ "-" ++ show option) (putAt (0x1698a50 + 2792 - stateAt) (word option) state)
                 ([live StopScanned 0 0 [0, 0], live StartDisplay 0 0 (pictureBuffers which 1), question WhiteBalance 0 0 0 0]
                   ++ (if which == 3 then [live StopScanned 0 0 [0, 0], live StopScanned 0 0 [0, 0]] else [live StopScannedAfterFrame 0 0 [0, 0], live StopScannedAfterFrame 0 0 [0, 0]] ++ picturesDone which))
             | (index, state) <- zip [0 ..] (take 2 starts), which <- [1, 3], option <- [0, 1] ]
          ++ [ Trial ("track-faces-" ++ show running' ++ "-" ++ show lines' ++ "-" ++ show across ++ "-" ++ show refused) state
                 (faceService running' : [Step (Live TrackFaces) refused (words32le [count, count * 7919 + lines', 1 + count, 0x42e40000, 0x42e8b000, lines', across, 0]) | count <- counts])
             | state <- take 1 starts
             , (running', lines', across, refused, counts) <-
                 [ (0, 480, 640, 0, [1]), (1, 480, 640, 0, [0, 1, 4]), (1, 480, 640, 0x101, [9, 10, 11]), (1, 240, 640, 0, [3, 10]), (1, 240, 320, 0, [2, 10]), (1, 480, 640, 1, [5])
                 , (1, 480, 320, 0, [1]), (1, 360, 640, 0, [1]), (1, 240, 800, 0, [1]) ] ]
          ++ [ Trial ("block-extent-" ++ show format) state
                 [ Step (Live BlockExtent) 0 (words32le [format, scale, 0, 0, 0, width, height, 0])
                 | scale <- [0 .. 3], (width, height) <- [(4896, 3264), (4952, 3265), (640, 1), (0x12345, 0xfffff)] ]
             | state <- take 1 starts, format <- [0 .. 3] ]
          ++ [ Trial ("service-tasks-" ++ show (index :: Int)) state steps | state <- take 1 starts, (index, steps) <- zip [0 ..] (chunks 6 ([question PeakActive number 0 0 0 | number <- [0x100 .. 0x107]] ++ [question RaiseOperations 0 0 0 0, question LowerOperations 0 0 0 0]
              ++ [question which 0 value number 0 | which <- [SetAuxiliary, HoldFlashLine, RequestLine], (value, number) <- [(1, 0), (0, 300), (1, 4095), (2, 7), (1, 0x12345)]])) ]
          ++ [ Trial ("service-reset-" ++ show index) state [faceService 3, question ResetServices 0 0 0 0] | (index, state) <- zip [0 :: Int ..] (take 3 starts) ]
          -- Each windows record belongs to one word of the list at 0x169964c.
          ++ [ Trial ("windows-" ++ show parts ++ "-" ++ show (cleared :: Word32)) (patched state ((0x169964c, words32le (replicate 15 1)) : [(0x169964c + 4 * word', word 0) | word' <- [cleared `mod` 15], cleared `mod` 3 == 0]))
                 ([Step (Live PlaceWindows) refused (windowsOf parts (draws (parts * 131 + cleared + at))) | (at, refused) <- [(1, 0), (2, 1), (3, 0)]] ++ [question PlaceConfigured refused 0 0 0 | refused <- [0, 1]])
             | state <- take 1 starts, parts <- [0 .. 7] ++ [8, 16, 32, 64, 128, 28, 163, 255, 160, 129], cleared <- [6 .. 13] ]
          ++ [ Trial ("windows-mode-" ++ show mode) (patched state [(0x169964c, words32le (replicate 15 1))]) [Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), question PlaceConfigured 0 0 0 0, question OffRatio 0 mode 0 0]
             | state <- take 1 starts, mode <- [0 .. 35] ]
          ++ [ Trial ("filter-level-" ++ show kind ++ "-" ++ show (index :: Int)) state levels
             | state <- take 1 starts, kind <- [0 .. 5]
             , (index, levels) <- zip [0 ..] (chunks 10 ([question SetFilterLevel 0 kind (level * 100) 0 | level <- [0 .. 16]] ++ [question SetFilterLevel 0 kind level 0 | level <- take 20 (map (`mod` 1700) (draws (kind + 3)))] ++ [question SetFilterLevel 1 kind 450 0, question SetFilterLevel 0 kind 0xff38 0])) ]
          where
           startOf which refused mode selection kind = Step (Live which) refused (words32le [mode, selection, kind, 0, cancelled, 0, 0, 0])
           faceService running' = Step SetService 0 (words32le (running' : [0x01010101 * index | index <- [1 .. 53]]))
           -- Seven records of width, height, top, left, both gaps and both counts, behind 16 bytes.
           windowsOf parts numbers = words32le [parts, 0, 0, 0, 0, 0, 0, 0] <> B.replicate 12 0 <> B.replicate 16 0 <> B.concat (map windowOf (chunks 8 (take 56 numbers)))
           windowOf numbers = case numbers of
             [width, height, top, left, rowGap, columnGap, rows, columns] ->
               words32le [width `mod` 5000, height `mod` 4000, top, left `mod` 5000] <> B.concat (map half [rowGap `mod` 300, columnGap `mod` 300]) <> B.pack [fromIntegral (rows `mod` 6), fromIntegral (columns `mod` 7), 0, 0]
             _ -> B.empty
        -- A store that is missing shows only where the place held something else.
        scrambled =
          [ Trial ("scrambled-" ++ show mode ++ "-" ++ show from) (patched state [(0x1699698 + 0x20, noise 0x640), (0x1699d78 + 0x14, noise 0x240), claimed'])
              ( Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)) : Step Status 0 (putAt 0x1c (words32le [600 + mode, 800]) (recordOf Status state))
              : case from of
                  0 -> [asked Start 0 0xff 1 15 1 numbers, third CompleteFrame, asked Update 0 0 0 15 1 (drop 50 numbers)]
                  1 -> [live StartDisplay 0 0 (pictureBuffers 3 mode), live ArmTracking 0 1 [0, 0], live ChangeDisplay 0 0 (pictureBuffers 3 (mode + 9))]
                  _ -> [started 0 (mode `mod` 6) numbers, shot CompleteFrame, switched BeginFrame] )
          | mode <- [0 .. 35], from <- [0 .. 2 :: Int], let numbers = draws (mode * 71 + 3), state <- take 1 (concatMap unstarted (take 1 starts))
          , let noise size = B.concat (map word (take (size `div` 4) (zipWith (\a b -> a `xor` (b `shiftL` 9)) (draws (mode + 501)) (draws (mode + 907)))))
                claimed' = (stateAt + 0xc, B.pack [0xff, 0x07]) ]
        claimed = (stateAt + 0xc, B.pack [0xff, 0x07])
        reached =
          [ Trial ("reach-level-" ++ show level) (patched state [claimed])
              (concat [[Step Parameters 0 (foldl' (\bytes (field, new) -> putAt field new bytes) (recordOf Parameters state) [(0x08, word value), (0x0c, word (value + 1))]), live ArmTracking 0 0 [0, 0]] | value <- [level, level + 5]])
          | state <- withScan, level <- [0 .. 16] ]
          ++ [ Trial ("reach-status-" ++ show field) (patched state [claimed]) [Step Status 0 (putAt field (word 3) (recordOf Status state)), Step Status 0 (putAt field (word 9) (recordOf Status state))]
             | state <- withScan, field <- [0x44, 0x48, 0x4c, 0x50, 0x64, 0x68, 0x6c, 0x70, 0x74, 0x78, 0xa0, 0xac] ]
          -- Only mode 1 is of kind 0, which selects its radial table by the option and by bit 1 of the scan limit.
          ++ [ Trial ("reach-radial-" ++ show option ++ "-" ++ show bits) (patched state [claimed])
                 ([Step Parameters 0 (putAt 0 (word 1) (recordOf Parameters state)), Step Status 0 (selected 6), Step Status 0 (selected 1)] ++ [live ArmTracking 0 (level `mod` 2) [0, 0] | level <- [0 .. 3]])
             | state <- withScan, option <- [48 .. 51], bits <- [0, 2], let selected level = putAt 0x8c (words32le [1, level, 1]) (putAt 0xc4 (half bits) (putAt 0x10 (word option) (recordOf Status state))) ]
          -- Two payloads, each claimed, held, released and pending or not.
          ++ [ Trial ("reach-payload-" ++ show mode ++ "-" ++ show bits) (patched state [(stateAt + 0xc, B.pack [0xff, 0x07]), (stateAt + 0x10, flagged 0), (stateAt + 0x14, flagged 1), (stateAt + 0x18, flagged 2)])
                 [Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), Step Parameters 0 (putAt 0 (word (mode + 1)) (recordOf Parameters state))]
             | state <- withScan, mode <- [0, 10, 12, 21], bits <- [0 .. 7 :: Word32], let flagged at = B.pack [if bits `shiftR` at .&. 1 == 1 then 3 else 0] ]
          ++ [ Trial ("reach-running-" ++ show number) (patched (running number state) [(0x1698a50 + 0xd8, B.pack [2, 3])])
                 [Step Parameters 0 (putAt 0 (word 12) (recordOf Parameters state)), Step Parameters 0 (putAt 0 (word 7) (recordOf Parameters state)), Step Status 0 (putAt 0xc (word 1) (recordOf Status state)), switched BeginFrame]
             | state <- take 1 (concatMap unstarted (take 1 starts)), number <- withoutContrast ]
          ++ [ Trial ("reach-drawn-" ++ show number ++ "-" ++ show (index :: Int)) (patched (running number state) [(0x1698a50 + 0xd8, B.pack [2, 3])]) (steps ++ [switched Close])
             | state <- take 1 (concatMap unstarted (take 1 starts)), number <- withoutContrast, (index, steps) <- zip [0 ..] (chunks 6 (drawn (number * 7717 + 5) 24 state)) ]
          ++ [ Trial ("reach-prepare-" ++ show at ++ "-" ++ show value) (patched state [(at, word value)]) [live PrepareDisplay 0 0 (pictureBuffers 3 1), live PrepareDisplay 0 0 (pictureBuffers 3 2)]
             | state <- take 1 (concatMap unstarted (take 1 starts)), (at, value) <- [(0x169953c, 36), (0x1698a50, 2), (0x1698a50 + 0x100, 1), (0x1698a50 + 0xac0, 1), (0x169953c, 7)] ]
          ++ [ Trial ("reach-size-" ++ show high ++ "-" ++ show wide) (patched state [claimed])
                 [Step Status 0 (putAt 0x0c (word mode) (putAt 0x1c (words32le size) (recordOf Status state))) | size <- [[high, wide], [wide, high]], mode <- [1, 2]]
             | state <- withScan, (high, wide) <- [(240, 320), (100, 320), (720, 1280), (3, 1280), (1080, 1920), (9, 1920)] ]
          -- Each status word of the scan's block at three values.
          ++ [ Trial ("reach-block-" ++ show mode ++ "-" ++ show field) (running 8 state)
                 (Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)) : [Step Status 0 (putAt 0x0c (word conversion) (putAt field (word value) (recordOf Status state))) | conversion <- [0, 1], value <- [1, 0, 2, 0xffffffff]])
             | state <- take 1 (concatMap unstarted (take 1 starts)), mode <- [1, 12], field <- [0xa8, 0xac, 0xb0, 0xb4, 0xb8, 0xbc, 0x5c, 0x18] ]
          ++ [ Trial ("reach-parts-" ++ show mode ++ "-" ++ show parts) state
                 [Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), asked Start 0 parts (mode `mod` 2) (parts `mod` 16) (mode `mod` 3) numbers, third CompleteFrame, asked Start 0 parts 1 15 0 numbers, asked Update 0 0 0 (parts `div` 16) 1 (drop 40 numbers), third StopNow]
             | state <- take 1 (concatMap unstarted (take 1 starts)), mode <- [0 .. 35], parts <- [0xff, (mode * 23) `mod` 256], let numbers = draws (mode * 41 + parts) ]
          -- Each of the three words marks one operation as taken by another caller.
          ++ [ Trial ("reach-taken-" ++ show at) (patched (running 47 state) [(at, word 1), (0x1698a50 + 0xd8, B.pack [2, 3])])
                 [live StartDisplay 0 0 (pictureBuffers 3 1), live ChangeDisplay 0 0 (pictureBuffers 3 2), live StopDisplay 0 0 [0, 0], live PrepareDisplay 0 0 (pictureBuffers 3 1), live StartPrepared 0 0 [0, 0], asked Start 0 0xff 1 15 0 (draws 9), asked Update 0 0 0 15 0 (draws 19), third StopAfterFrame, third StopNow]
             | state <- take 1 (concatMap unstarted (take 1 starts)), at <- [0x1698a50 + 0xabc, 0x1698a50 + 0xac0, 0x1698a50 + 0xac4] ]
        focusedFaults =
          [ Trial "fault-log-one" (patched idle [(0x1699626, half 1)])
              [live StartDisplay 0 0 (pictureBuffers 3 4)]
          | idle <- faultStarts ]
          ++ [ Trial "fault-rectangle-mask" (patched (running 8 idle) [(stateAt + 8, B.pack [0x40]), (0x1699698, word 0)])
                 [Step Parameters 0 (recordOf Parameters idle)]
             | idle <- faultStarts ]
          ++ [ Trial ("fault-mode-hold-" ++ show profile) (patched (running 2 idle)
                   [(stateAt + 2, B.pack [0x80]), (stateAt + 0x14, B.pack [0x10]), (stateAt + 0x18, B.pack [0])])
                 [Step Parameters 0 (putAt 0 (word profile) (putAt 0x38 (words32le [1, 0, 0, 1]) (recordOf Parameters idle)))]
             | idle <- faultStarts, profile <- [0, 1, 10, 12] ]
          ++ [ Trial ("fault-follow-" ++ label) (patched idle
                   [(0x1699584 + 0x90, word 0x1020304), (0x1699688 + 8, word 3)])
                 [live which 0 1 (pictureBuffers 3 4)]
             | idle <- faultStarts, (label, which) <- [("display", StartDisplay), ("readout", StartReadoutPair)] ]
          ++ [ Trial ("fault-grid-gain-" ++ show gain) (patched (running 8 idle)
                   [(stateAt + 8, B.pack [2]), (0x1698a50 + 0x518, words32le [0x004b004b, 2, 0x00010001]), (0x1698a50 + 0x548, words32le [gain, 0])])
                 [Step Parameters 0 (putAt 0x10 (words32le [1, 10000, 10000]) (recordOf Parameters idle))]
             | idle <- faultStarts, gain <- [0, 1] ]
        faultStarts = take 1 (concatMap unstarted (take 1 starts))
        withScan = take 1 (drop 1 (concatMap unstarted (take 1 starts)))
        -- The port has no contrast statistics (bit 4), whose window a new mode changes.
        withoutContrast = [number | number <- [0 .. 63], number .&. 16 == 0]
        -- The configuration serves as statistics: its words differ, and three buffers lie apart in it.
        summary parts mode numbers = case numbers of
          tag : rest -> Step (Live SummarizeStatistics) 0
            (words32le ([parts, configuration + 0x1000 + 0x800 * (mode `mod` 5), 0, tag, 0, configuration + 0x20000, configuration + 0x30000, 0] ++ [0, 0, 0]) <> words32le ([word' `mod` (if parts .&. 0x10 /= 0 then 3 else 200) | word' <- take 10 rest] ++ take 3 (drop 10 rest)))
          _ -> Step (Live SummarizeStatistics) 0 B.empty
        summaries =
          [ Trial ("asks-summary-" ++ show parts ++ "-" ++ show mode) state [Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), summary parts mode numbers]
          | state <- take 1 starts, mode <- [0 .. 12] ++ [20, 29, 35], parts <- [0 .. 31]
          -- With a measured summary of a buffer stock reads the areas without asking.
          , parts .&. 7 /= 5, let numbers = draws (mode * 67 + parts + 11) ]
        asks =
          [ Trial ("asks-" ++ show (start :: Int) ++ "-" ++ show mode) state
              ([Step Parameters 0 (putAt 0 (word mode) (putAt 0x10 (words32le [mode `mod` 3, 100, 100]) (recordOf Parameters state)))]
                ++ [question AspectSum 0 mode (signed 4001 0) (signed 4001 1), question LineLength 0 (mode `mod` 9) 0 0]
                ++ [question LimitClass 0 (mode `mod` 2) (fromIntegral level) limit | (level, limit) <- [(mode' * 60 - 300, signed 1500 2), (mode' * 37, signed 1500 3), (mode' * 29, 0xffff8000)]]
                ++ [question LevelReached (oneOf [0x100, 0x1cb, 0x1cc, 0x1cd, 0x1ff, 1, 0x105] (mode + fromIntegral at)) flag 0 0 | (at, flag) <- zip [0 :: Int ..] [0, 1, 0, 1]])
          | (start, state) <- zip [0 ..] (take 3 starts), mode <- [0 .. 35]
          , let mode' = fromIntegral mode * 2 :: Int
                signed range at = draws (mode * 71 + fromIntegral start * 13 + 7) !! at `mod` range - range `div` 2 ]
        -- One picture as stock shows it, then every set of pending parts, and each call of the commit refused once.
        commits =
          [ Trial ("asks-commit-" ++ show pending ++ "-" ++ show refused) (patched state [(0x169b458, word pending), (0x169b45c, words32le (take 8 (draws (pending + 3)))), (0x169b480, word (pending * 7))])
              [question CommitDisplay refused 0x1034000 0 0, question CommitDisplay 0 0x1034000 0 0, placed (drop 5 (draws (pending + 9))), live ShowPicture 0 (pending `mod` 2) [0, 0], question CommitDisplay 0 0x1034000 0 0, question CommitDisplay 0 0x1034000 0 0]
          | state <- take 1 (concatMap unstarted (take 1 starts)), (pending, refusals') <- [(pending, [0]) | pending <- [0, 1, 4, 5, 0x10, 0x11, 0x14, 0x40, 0x41, 0x55, 0x2a, 0x80]] ++ [(0x55, [1 .. 10])], refused <- refusals' ]
        begins =
          [ Trial ("display-begin-" ++ show option ++ "-" ++ show mode) state
              ([Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), live BeginDisplay 0 option (pictureBuffers which mode), question ReadParameters 0 0 0 0, question ReadStatus 0 0 0 0, question SensorMode 0 0 0 0] ++ picturesDone which ++ [live StopDisplay 0 0 [0, 0], live BeginDisplay 0 (1 - min 1 option) (pictureBuffers which mode)])
          | state <- take 1 (concatMap unstarted (take 1 starts)), option <- [0, 1, 7], mode <- [0 .. 35], let which = 1 + mode `mod` 3 ]
        holds =
          [ Trial ("asks-hold-" ++ show (start :: Int) ++ "-" ++ show (beside :: Int) ++ "-" ++ show refused) state
              [question HoldOutput refused 0 0 0, question HoldOutput 0 0 0 0, question HoldOutput 0 0 0 0, started 0 1 (draws 5), question ReleaseOutput 0 0 0 0, question HoldOutput 0 0 0 0, shot StopAfterFrame, shot CompleteFrame, question ReleaseOutput 0 0 0 0, question ReleaseOutput 0 0 0 0]
          | (start, recorded) <- zip [0 ..] (take 3 starts), (beside, state) <- zip [0 ..] (unstarted recorded), refused <- [0, 1, 2]]
        faceRefusals =
          [ Trial ("faces-refused-" ++ show source ++ "-" ++ show refused) state
              [ service 1 0 0 0 0 0 0, faceStep ArmFaceSearch 0 source 100 0 0 facesFound 0, faceStep SearchFaces refused 0 0 1 0 0 0x50000000, faceStep SearchFaces 0 0 0 1 0 0 0x50000000
              , faceStep CompleteFaceSearch refused 0 0 0 0 0 0, faceStep CancelFaceSearch refused 0 0 0 0 cancelled 0, faceStep CancelFaceSearch 0 0 0 0 0 cancelled 0, faceStep CompleteCancel 0 0 0 0 0 0 0 ]
          | state <- take 1 (concatMap unstarted (take 1 starts)), source <- [0, 3, 4], refused <- [1, 2] ]
        prepared =
          [ Trial ("display-prepared-" ++ show (start :: Int) ++ "-" ++ show mode) state
              ([Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state)), live PrepareDisplay 0 0 (pictureBuffers which mode), live PrepareDisplay 0 0 (pictureBuffers which mode)]
                ++ [switched BeginFrame | even mode] ++ [live StopDisplayAfterFrame 0 0 [0, 0] | mode `mod` 6 == 5] ++ [live StartPrepared 0 0 [0, 0]] ++ picturesDone which ++ [live ChangeDisplay 0 0 (pictureBuffers which (mode + 1))] ++ picturesDone which
                ++ (if odd mode then [live StopDisplay 0 0 [0, 0]] else [live StopDisplayAfterFrame 0 0 [0, 0]] ++ picturesDone which))
          | (start, recorded) <- zip [0 ..] (take 3 starts), state <- take 1 (unstarted recorded), mode <- [0 .. 35], let which = 1 + (mode + fromIntegral start) `mod` 3 ]
        preparedRefusals =
          [ Trial ("display-prepared-refused-" ++ show which ++ "-" ++ show refused) state
              [live PrepareDisplay refused 0 (pictureBuffers which refused), live PrepareDisplay 0 0 (pictureBuffers which 9), live StartPrepared 0 0 [0, 0], live StopDisplay 0 0 [0, 0]]
          | state <- take 1 (concatMap unstarted (take 1 starts)), which <- [1, 2, 3 :: Word32], refused <- [1 .. 16] ]
        preparedStartRefusals =
          [ Trial ("display-prepared-refused-start-" ++ show which ++ "-" ++ show refused) state
              [live PrepareDisplay 0 0 (pictureBuffers which refused), live StartPrepared refused 0 [0, 0]]
          | state <- take 1 (concatMap unstarted (take 1 starts)), which <- [1, 2, 3 :: Word32], refused <- [1, 2], refused == 1 || which == 3 ]
        readoutPictures which = replicate (if which == 3 then 2 else 1) (live ReadoutPicture 0 0 [0, 0])
        readout =
          [ Trial ("readout-" ++ show (start :: Int) ++ "-" ++ show (beside :: Int) ++ "-" ++ show mode) state
              ([Step Parameters 0 (putAt 0 (word mode) (recordOf Parameters state))] ++ [live StartDisplay 0 0 (pictureBuffers 3 5) | odd beside]
                ++ [live StartReadoutPair 0 (mode `mod` 4) (pictureBuffers which mode)] ++ readoutPictures which ++ [switched BeginFrame]
                ++ (if mode `mod` 4 == 3 then [switched StopController] else [live StopReadoutPair 0 0 [0, 0], live StopReadoutPair 0 0 [0, 0]] ++ readoutPictures which ++ readoutPictures which)
                ++ [live StopDisplay 0 0 [0, 0] | odd beside])
          | (start, recorded) <- zip [0 ..] (take 3 starts), (beside, state) <- zip [0 ..] (concatMap (replicate 2) (take 1 (unstarted recorded))), mode <- [0 .. 35], let which = 1 + (mode + fromIntegral start) `mod` 3 ]
        readoutRefusals =
          [ Trial ("readout-refused-" ++ show which ++ "-" ++ show refused) state [live StartReadoutPair refused 1 (pictureBuffers which refused), live StartReadoutPair 0 1 (pictureBuffers which 9), live StopReadoutPair 0 0 [0, 0], live ReadoutPicture (refused `mod` 4) 0 [0, 0], live ReadoutPicture 0 0 [0, 0]]
          | state <- take 1 (concatMap unstarted (take 1 starts)), which <- [1, 2, 3 :: Word32], refused <- [1 .. 16] ]
        readoutClosed = [Trial ("readout-closed-" ++ show at ++ "-" ++ show value) (putAt (at - stateAt) (word value) state) [live ReadoutPicture 0 0 [0, 0], live StopReadoutPair 0 0 [0, 0], live StartReadoutPair 0 1 (pictureBuffers 3 1), live ReadoutPicture 0 0 [0, 0]]
          | state <- take 1 (concatMap unstarted (take 1 starts)), (at, value) <- [(0x1698a50, 2), (0x169953c, 36), (0x1698a50 + 0xabc, 1), (0x1698a50 + 0x300, 1), (0x1698a50 + 0x300, 3), (0x1698a50 + 0x300, 4)]]
        -- FAULTS is a number, or @ and the addresses of the words in hex with + between them. It may name prefixes after a
        -- colon, with commas between them; then only the trials of those names run. With ! the configuration is varied.
        (faultCount, chosenPrefix) = drop 1 <$> break (== ':') faultText
        prefixes = words (map (\letter -> if letter == ',' then ' ' else letter) chosenPrefix)
        trials = filter (\trial -> null prefixes || any (`isPrefixOf` trialName trial) prefixes) (replay ++ modes ++ settings ++ refusals ++ derived ++ profileQuestions ++ summaries ++ kinds' ++ services ++ scrambled ++ reached ++ focusedFaults ++ limits ++ channel ++ channelRefusals ++ closed ++ raw ++ rawBesideThird ++ rawRefusals ++ rawClosed ++ frame ++ switches ++ switchRefusals ++ display ++ displayRefusals ++ displayClosed ++ prepared ++ preparedRefusals ++ preparedStartRefusals ++ picturePlaces ++ watches ++ faces ++ faceRefusals ++ asks ++ holds ++ commits ++ begins ++ readout ++ readoutRefusals ++ readoutClosed)
        differing a b = [at | (at, x, y) <- zip3 [stateAt, stateAt + 4 ..] (wordsOf a) (wordsOf b), x /= y]
    putStrLn (show (length calls) ++ " recorded calls with state, " ++ show (length distinct) ++ " distinct, " ++ show (length changing) ++ " change the state; " ++ show (length starts) ++ " starting states")
    results <- run "compare" probe trials
    let findings = map fst results
    natural <- forM (if null prefixes || prefixes == ["call"] then zip distinct findings else []) $ \(call, found) -> case found of
      Found {foundState = left} | left == recordedAfter call -> pure True
                                | otherwise -> False <$ putStrLn ("stock natively differs from the recording at " ++ unwords (map hex (take 8 (differing left (recordedAfter call)))))
      Stopped _ -> pure False
    good <- forM (zip trials findings) $ \(trial, found) -> case found of
      Stopped at -> False <$ putStrLn ("STOPPED " ++ trialName trial ++ " " ++ at)
      Found {foundDifferent = 0, foundSteps = steps} -> pure (fromIntegral steps == length (trialSteps trial))
      Found {foundDifferent = different, foundFirst = first} -> False <$ putStrLn ("DIFFERENT " ++ trialName trial ++ ": " ++ show different ++ " steps, first " ++ describe trial first)
    let achieved = [(trial, [(stepSettings step, effectsOf bits) | (step, bits) <- zip (trialSteps trial) effects, stepRefused step == 0 || stepRefused step >= answeredAreas]) | (trial, Found {foundEffects = effects}) <- zip trials findings]
        does settings' effects = all (`elem` effects) (required settings')
        entriesRun = nub (concatMap (map stepSettings . trialSteps) trials)
        idleEntries = [settings' | settings' <- entriesRun, not (or [does settings' effects | (_, steps) <- achieved, (one, effects) <- steps, one == settings'])]
        idleTrials = [trialName trial | (trial, steps) <- achieved, startsOutput trial, not (or [Succeeds `elem` effects && Starts `elem` effects | (_, effects) <- steps])]
        counted = null idleEntries && null idleTrials
    forM_ entriesRun $ \settings' -> do
      let made = [effects | (_, steps) <- achieved, (one, effects) <- steps, one == settings']
      putStrLn ("STOCK " ++ show settings' ++ " " ++ show (required settings') ++ ": " ++ show (length (filter (does settings') made)) ++ " of " ++ show (length made))
    forM_ idleEntries $ \settings' -> putStrLn ("STOCK NEVER DID " ++ show settings')
    forM_ idleTrials $ \name -> putStrLn ("STOCK STARTED NOTHING " ++ name)
    let numbered = V.fromList trials
        -- Trials from different states follow each other, so that the 120 of a fault differ.
        spread = concat (transpose (chunks 23 (reverse (zip [0 :: Int ..] (map snd results)))))
        reaching = foldl' (\seen (index, took) -> foldl' (\known at -> M.insertWith (\_ others -> if length others < 120 then index : others else others) at [index] known) seen (S.toList took)) M.empty spread
        places = filter ((`M.member` reaching) . fst) (ownedWords probe)
        aimed = case faultCount of
          '@' : addresses -> Just [read ("0x" ++ address) :: Word32 | address <- words (map (\letter -> if letter == '+' then ' ' else letter) addresses)]
          _ -> Nothing
        wanted = maybe (read faultCount) length aimed :: Int
        chosen = case aimed of
          Just addresses -> filter ((`elem` addresses) . fst) places
          Nothing -> [places !! (index * length places `div` wanted) | and good, index <- [0 .. wanted - 1], not (null places)]
        noticing _ [] = pure False
        noticing run' (some : more) = do
          seen <- run' some
          if or [case found of Stopped _ -> True; Found {foundDifferent = different} -> different > 0 | found <- seen] then pure True else noticing run' more
    faults <- forM chosen $ \(at, offset) -> do
      elf <- either fail pure (E.parseElf (faulted offset probeBytes))
      noticed <- noticing (fmap (map fst) . run "fault" elf) (chunks 10 [numbered V.! index | index <- reverse (reaching M.! at)])
      unless noticed (putStrLn ("UNNOTICED fault at " ++ hex at))
      pure (at, noticed)
    writeFile (output </> "idle.txt") (unlines [hex at | at <- S.toAscList owned, at `M.notMember` reaching])
    readIORef stockReached >>= writeFile (output </> "stock-reached.txt") . unlines . map hex . S.toAscList
    let passed = counted && and good && and natural && length faults == wanted
        steps = sum [toInteger (foundSteps found) | found@Found {} <- findings]
        calledOut = sum [toInteger (foundOutgoing found) | found@Found {} <- findings]
        refusedStarts = sum [toInteger (foundRefusals found) | found@Found {} <- findings]
        count = length . filter id
        document = object
          [ "suite" .= ("pipeline-controller-state" :: String), "owned_words" .= S.size owned, "only" .= chosenPrefix, "passed" .= passed, "ffboot_sha256" .= sha256Hex (sha256 boot), "probe_sha256" .= sha256Hex (sha256 probeBytes)
          , "recorded" .= length distinct, "recorded_as_in_the_run" .= count natural, "trials" .= length trials, "equal" .= count good, "steps" .= steps, "calls_out" .= calledOut, "refused_starts" .= refusedStarts, "idle_entries" .= map show idleEntries, "idle_trials" .= idleTrials
          , "effective_words" .= length places, "faults" .= length faults, "unnoticed" .= [hex at | (at, False) <- faults] ]
    putStrLn (show (count natural) ++ " of " ++ show (length natural) ++ " recorded calls leave the recorded RAM; " ++ show (count good) ++ " of " ++ show (length good) ++ " trials equal, " ++ show steps ++ " calls, " ++ show calledOut ++ " calls out, " ++ show refusedStarts ++ " refused starts as intended or listed above; "
      ++ show (count (map snd faults)) ++ " of " ++ show (length faults) ++ " faults noticed, " ++ show (length places) ++ " of " ++ show (S.size owned) ++ " words took effect")
    BL.writeFile (output </> "report.json") (encode document)
    lookupEnv "XM1_RUN_RESULT" >>= mapM_ (\directory -> BL.writeFile (directory </> "state.json") (encode document))
    forM_ [() | not passed] (const exitFailure)
  _ -> fail "usage: pipeline-controller-state RUNNER STOCK_FFBOOT PROBE_ELF RECORDING FAULTS OUTPUT"
  where
    describe trial first = case first of
      [step, place, stock, owned] -> "step " ++ show step ++ " " ++ show (map stepSettings (take 1 (drop (fromIntegral step) (trialSteps trial))))
        ++ (if place >= 0x300000 then " service " ++ hex (place - 0x300000) else if place == 0x200000 then " refusal, code" else if place >= 0x100000 then " call word " ++ show (place - 0x100000) else " at " ++ hex (stateAt + place)) ++ " stock " ++ hex stock ++ " owned " ++ hex owned
      _ -> "unknown"
