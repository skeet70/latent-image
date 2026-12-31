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
import Data.Bits (shiftL, shiftR, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (isPrefixOf, nubBy, transpose)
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

data Settings = Parameters | Status | Third !Action | Primary !Action deriving (Eq, Show)

data Recorded = Recorded {recordedSettings :: !Settings, recordedBefore, recordedAfter :: !B.ByteString}

data Step = Step {stepSettings :: Settings, stepRefused :: Word32, stepRecord :: B.ByteString}

data Trial = Trial {trialName :: String, trialState :: B.ByteString, trialSteps :: [Step]}

data Finding = Stopped !String | Found {foundSteps, foundDifferent, foundOutgoing :: !Word32, foundFirst :: ![Word32], foundState :: !B.ByteString}

stateAt, stateEnd, stepsAt, probeState, configuration, recordBytes, statusBytes, parameterBytes, parametersOffset, statusOffset :: Word32
stateAt = 0x1698a34
stateEnd = 0x169cefc
stepsAt = 0xd00000
probeState = 0xc10000
configuration = 0x1acd800
recordBytes = 0x12c
statusBytes = 200
parameterBytes = 0x48
parametersOffset = 0x169953c - stateAt
statusOffset = 0x1699584 - stateAt

-- | Stock code that the two entries reach, with its tables.
stockCode :: [(String, Extent)]
stockCode =
  [ ("copy", Extent 0x4357c 0x43620), ("word-divide", Extent 0x4d978 0x4db54), ("scan-limits", Extent 0x690924 0x690ce4)
  , ("configuration", Extent 0x69f8fc 0x6a0028), ("radial", Extent 0x6e30c4 0x6e3b38), ("text", Extent 0x721b04 0x72232c)
  , ("load-test", Extent 0x73abec 0x73ac0c), ("interface", Extent 0x73ec0c 0x742250), ("index", Extent 0x74677c 0x74f000), ("lens-zones", Extent 0x772f28 0x7730c8)
  , ("scan-limit-tables", Extent 0x824bc4 0x828094), ("logarithm", Extent 0x894778 0x8948dc), ("divide", Extent 0x897aec 0x89cb00), ("light-sources", Extent 0x940b00 0x940d00)
  , ("scan-take", Extent 0xd5d25c 0xd5d268), ("scan", Extent 0xd5d294 0xd5e1d4), ("scan-parts", Extent 0xd5e208 0xd6c000), ("scan-settings", Extent 0xd77590 0xd7a000), ("payloads", Extent 0xda0758 0xda2600)
  , ("gains", Extent 0xdaa46c 0xdac100), ("controller", Extent 0xed7588 0xede4b8), ("controller-rest", Extent 0xede4e0 0xef7900)
  , ("levels", Extent 0x10033fc 0x1023000) ]
  -- For a mode without gains stock reads the byte before the configuration; it is 0 here.
  ++ [("before-configuration", Extent (configuration - 16) configuration)]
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
  , (0xda035c, "xm1_record_point"), (0xda03fc, "xm1_record_point_mode")
  , (0x7235d8, "xm1_record_enter_critical"), (0x7236b0, "xm1_record_leave_critical") ]

ramRegions :: [(String, Word32, Word32)]
ramRegions =
  [ ("grants", 0x14c0500, 0x40), ("payload-buffers", 0x14c5900, 0x13700), ("quad-hold", 0x1690400, 0x40), ("levels-state", 0x16f8500, 0x200) ]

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
  | (label, choices) <- [("primary", primary), ("scanning", scanning), ("alternative", alternative), ("radial", radial), ("holding", holding)], (index, patches) <- zip [0 :: Int ..] choices ]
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

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  [runner, bootPath, probePath, recordingPath, faultText, output] -> do
    exists <- doesPathExist output
    unless (not exists) (fail "output exists")
    createDirectoryIfMissing True output
    hSetBuffering stdout LineBuffering
    boot <- B.readFile bootPath
    probeBytes <- B.readFile probePath
    probe <- either fail pure (E.parseElf probeBytes)
    (samples, calls) <- eitherDecodeFileStrict recordingPath >>= either fail pure >>= either fail pure . recording
    [entry, reportAt, stateTop, delivery, rawDelivery] <- mapM (symbol probe) ["xm1_compare", "XM1_REPORT", "probe_state_end", "xm1_record_delivery", "xm1_record_raw_delivery"]
    recorders <- forM (bytewise : outgoing) $ \(at, name) -> (,) at <$> symbol probe name
    (ramAt, ram) <- maybe (fail "no RAM in the sample full") pure (M.lookup ("full", 0) samples)
    (configurationAt, configured) <- maybe (fail "no configuration in the sample live") pure (M.lookup ("live", 0) samples)
    unless (configurationAt == configuration) (fail "the configuration lies elsewhere")
    let stock = B.take 0xff0000 (B.drop (fromIntegral base) boot)
        withConfiguration = stock <> B.replicate (fromIntegral (configuration - base) - B.length stock) 0 <> configured
        image = foldl' (\bytes (at, to) -> putAt (at - base) (words32le [0xe51ff004, to]) bytes) withConfiguration recorders
        small = [("record-" ++ hex at, Extent at (at + 8)) | (at, _) <- bytewise : outgoing, and [at < low || at >= high | (_, Extent low high) <- stockCode]]
        code elf = Code
          { codeImageBase = base
          , codeExtents = [("probe", probeExtent elf)]
          , codeStockFunctions = []
          , codeRetained = stockCode ++ small
          , codeRetainedFunctions = [(low, high - low) | (_, Extent low high) <- stockCode ++ small] }
        same name at bytes = DataRegion name at bytes bytes
        fixed = [same name at (slice (at - ramAt) size ram) | (name, at, size) <- ramRegions]
          ++ [same "scan-table" 0x1467a80 (slice (0x1467a80 - base) 0x80 boot), same "configuration-pointer" 0x96ca50 (word configuration), same "load-test-state" 0x9134f8 (word 0), same "report" probeState (B.replicate (fromIntegral (stateTop - probeState)) 0)]
        -- Stock's 0x1006360 reads the mode from the exposure task's state.
        moded trial region
          | dataName region == "levels-state", mode : _ <- [B.take 4 (stepRecord step) | step <- trialSteps trial, stepSettings step == Parameters] ++ [slice parametersOffset 4 (trialState trial)] =
              same "levels-state" (dataAddress region) (putAt (0x16f8558 - dataAddress region) mode (dataInitial region))
          | otherwise = region
        scenario trial = Scenario (trialName trial) entry
          (same "state" stateAt (trialState trial) : same "steps" stepsAt (B.concat (map encodeStep (trialSteps trial))) : map (moded trial) fixed)
          [Call entry [stepsAt, fromIntegral (length (trialSteps trial))] [] True] [] [] Nothing
        finding observed
          | observationRunnerStatus observed /= "returned" = Stopped (observationRunnerStatus observed ++ " " ++ show (observationRegisters observed))
          | otherwise = case wordsOf (B.drop (fromIntegral (reportAt - probeState)) (memory probeState observed)) of
              steps : different : out : first -> Found steps different out (take 4 first) (memory stateAt observed)
              _ -> Stopped "short report"
        run label elf some = concat <$> mapM (batch label elf) (chunks 10 some)
        batch label elf some = do
          createDirectoryIfMissing True (output </> label)
          observed <- runRoleWithin (Limits 4000000 10000) runner (output </> label) (code elf) image (Owned "owned" elf) (map scenario some)
          unless (all (not . null . observationRunnerStatus) observed) (fail (label ++ ": the runner refused a case, see its report"))
          found <- mapM (evaluate . settled . finding) observed
          took <- forM some $ \trial -> do
            passed <- eitherDecodeFileStrict (output </> label </> "owned" </> (trialName trial ++ "-owned.report.json")) >>= either fail pure >>= either fail pure . effective
            evaluate (S.fromDistinctAscList (S.toAscList (S.intersection owned (S.fromList passed))))
          removeDirectoryRecursive (output </> label)
          pure (zip found took)
        settled found = case found of
          Found {foundFirst = first} -> sum first `seq` found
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
                ++ [asked Update 0 0 0 (1 + mode `mod` 15) (mode `div` 2 `mod` 2) (drop 80 numbers), third CompleteFrame] ++ closing)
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
        -- FAULTS may name a prefix after a colon; then only the trials of that name run.
        (faultCount, chosenPrefix) = drop 1 <$> break (== ':') faultText
        trials = filter ((chosenPrefix `isPrefixOf`) . trialName) (replay ++ modes ++ settings ++ refusals ++ derived ++ limits ++ channel ++ channelRefusals ++ closed ++ raw ++ rawBesideThird ++ rawRefusals ++ rawClosed)
        differing a b = [at | (at, x, y) <- zip3 [stateAt, stateAt + 4 ..] (wordsOf a) (wordsOf b), x /= y]
    putStrLn (show (length calls) ++ " recorded calls with state, " ++ show (length distinct) ++ " distinct, " ++ show (length changing) ++ " change the state; " ++ show (length starts) ++ " starting states")
    results <- run "compare" probe trials
    let findings = map fst results
    natural <- forM (if null chosenPrefix then zip distinct findings else []) $ \(call, found) -> case found of
      Found {foundState = left} | left == recordedAfter call -> pure True
                                | otherwise -> False <$ putStrLn ("stock natively differs from the recording at " ++ unwords (map hex (take 8 (differing left (recordedAfter call)))))
      Stopped _ -> pure False
    good <- forM (zip trials findings) $ \(trial, found) -> case found of
      Stopped at -> False <$ putStrLn ("STOPPED " ++ trialName trial ++ " " ++ at)
      Found {foundDifferent = 0, foundSteps = steps} -> pure (fromIntegral steps == length (trialSteps trial))
      Found {foundDifferent = different, foundFirst = first} -> False <$ putStrLn ("DIFFERENT " ++ trialName trial ++ ": " ++ show different ++ " steps, first " ++ describe trial first)
    let numbered = V.fromList trials
        -- Trials from different states follow each other, so that the 120 of a fault differ.
        spread = concat (transpose (chunks 23 (reverse (zip [0 :: Int ..] (map snd results)))))
        reaching = foldl' (\seen (index, took) -> foldl' (\known at -> M.insertWith (\_ others -> if length others < 120 then index : others else others) at [index] known) seen (S.toList took)) M.empty spread
        places = filter ((`M.member` reaching) . fst) (ownedWords probe)
        wanted = read faultCount :: Int
        chosen = [places !! (index * length places `div` wanted) | and good, index <- [0 .. wanted - 1], not (null places)]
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
    let passed = and good && and natural && length faults == wanted
        steps = sum [toInteger (foundSteps found) | found@Found {} <- findings]
        calledOut = sum [toInteger (foundOutgoing found) | found@Found {} <- findings]
        count = length . filter id
        document = object
          [ "suite" .= ("pipeline-controller-state" :: String), "owned_words" .= S.size owned, "only" .= chosenPrefix, "passed" .= passed, "ffboot_sha256" .= sha256Hex (sha256 boot), "probe_sha256" .= sha256Hex (sha256 probeBytes)
          , "recorded" .= length distinct, "recorded_as_in_the_run" .= count natural, "trials" .= length trials, "equal" .= count good, "steps" .= steps, "calls_out" .= calledOut
          , "effective_words" .= length places, "faults" .= length faults, "unnoticed" .= [hex at | (at, False) <- faults] ]
    putStrLn (show (count natural) ++ " of " ++ show (length natural) ++ " recorded calls leave the recorded RAM; " ++ show (count good) ++ " of " ++ show (length good) ++ " trials equal, " ++ show steps ++ " calls, " ++ show calledOut ++ " calls out; "
      ++ show (count (map snd faults)) ++ " of " ++ show (length faults) ++ " faults noticed, " ++ show (length places) ++ " of " ++ show (S.size owned) ++ " words took effect")
    BL.writeFile (output </> "report.json") (encode document)
    lookupEnv "XM1_RUN_RESULT" >>= mapM_ (\directory -> BL.writeFile (directory </> "state.json") (encode document))
    forM_ [() | not passed] (const exitFailure)
  _ -> fail "usage: pipeline-controller-state RUNNER STOCK_FFBOOT PROBE_ELF RECORDING FAULTS OUTPUT"
  where
    describe trial first = case first of
      [step, place, stock, owned] -> "step " ++ show step ++ " " ++ show (map stepSettings (take 1 (drop (fromIntegral step) (trialSteps trial))))
        ++ (if place >= 0x100000 then " call word " ++ show (place - 0x100000) else " at " ++ hex (stateAt + place)) ++ " stock " ++ hex stock ++ " owned " ++ hex owned
      _ -> "unknown"
