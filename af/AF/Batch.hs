{-# LANGUAGE OverloadedStrings, ScopedTypeVariables #-}
-- Bounded synthetic autofocus batches over the Rust candidate controller.
module AF.Batch (runBatch) where

import Control.Exception (Exception, IOException, bracket, catch, throwIO, try)
import Control.Monad (forM, forM_, unless, when)
import Data.Aeson (Value (..))
import Data.Bits (shiftR, xor)
import Data.Char (isAsciiLower, isDigit)
import Data.IORef (IORef, newIORef, readIORef, writeIORef)
import Data.List (intercalate, mapAccumL, nub)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import qualified Data.Vector as V
import Data.Word (Word64)
import FujiAF.Host hiding (sha256)
import FujiAF.JSON (decodeStrict, encodeCanonical)
import FujiAF.SHA256 (sha256)
import System.Directory (doesPathExist)
import System.Exit (ExitCode (..))
import System.FilePath (isRelative, takeDirectory, (</>))
import System.IO (Handle, IOMode (WriteMode), hClose, hFlush, hGetLine, hPutStrLn, openBinaryFile)
import System.Process (CreateProcess (..), ProcessHandle, StdStream (..), createProcess, proc, terminateProcess, waitForProcess)
import System.Timeout (timeout)
import Text.Read (readMaybe)

newtype SessionId = SessionId String
newtype SceneId = SceneId String deriving (Eq, Ord)
newtype Seed = Seed Word64
newtype Position = Position Integer deriving (Eq, Ord)
newtype Travel = Travel Integer deriving (Eq, Ord)
newtype Count = Count Int deriving (Eq, Ord)
newtype Optimum = Optimum Integer

data Candidate = A0Structural | A1 | A2 | A3Libcamera deriving (Eq, Ord)
instance Show Candidate where
  show A0Structural = "A0-structural"
  show A1 = "A1"
  show A2 = "A2"
  show A3Libcamera = "A3-libcamera"

candidateText :: Candidate -> String
candidateText = show

parseCandidate :: String -> Maybe Candidate
parseCandidate "A0-structural" = Just A0Structural
parseCandidate "A1" = Just A1
parseCandidate "A2" = Just A2
parseCandidate "A3-libcamera" = Just A3Libcamera
parseCandidate _ = Nothing

data Direction = FromLow | FromHigh deriving (Eq, Ord, Show)

directionText :: Direction -> String
directionText FromLow = "from-low"
directionText FromHigh = "from-high"

parseDirection :: String -> Maybe Direction
parseDirection "from-low" = Just FromLow
parseDirection "from-high" = Just FromHigh
parseDirection _ = Nothing

data Policy = BaselinePolicy | CandidatePolicy deriving (Eq, Show)

otherPolicy :: Policy -> Policy
otherPolicy BaselinePolicy = CandidatePolicy
otherPolicy CandidatePolicy = BaselinePolicy

data SceneSpec = SceneSpec
  { sceneId :: SceneId
  , sceneCurvePath :: FilePath
  }

data PairSpec = PairSpec
  { pairBaseline :: Candidate
  , pairCandidate :: Candidate
  }

data Limits = Limits
  { limitMinPosition :: Position
  , limitMaxPosition :: Position
  , limitAttemptTravel :: Travel
  , limitAttemptObservations :: Count
  , limitAttemptFrames :: Count
  , limitSessionAttempts :: Count
  , limitSessionTravel :: Travel
  }

data BatchSpec = BatchSpec
  { specSession :: SessionId
  , specSeed :: Seed
  , specScenes :: [SceneSpec]
  , specPair :: PairSpec
  , specStartCount :: Count
  , specMargin :: Integer
  , specStageOffset :: Travel
  , specDirections :: [Direction]
  , specRepeats :: Count
  , specLimits :: Limits
  }

data Curve = Curve
  { curveOptimum :: Optimum
  , curveLow :: Position
  , curveHigh :: Position
  , curvePoints :: [(Position, Integer)]
  }

data Scene = Scene
  { loadedSceneSpec :: SceneSpec
  , loadedCurve :: Curve
  , loadedStarts :: [Position]
  }

data PairPlan = PairPlan
  { planScene :: Scene
  , planStartIndex :: Int
  , planStart :: Position
  , planDirection :: Direction
  , planRepeat :: Int
  }

data PlannedAttempt = PlannedAttempt
  { attemptPair :: PairPlan
  , attemptPolicy :: Policy
  , attemptSlot :: Int
  , attemptSequence :: Int
  }

data Failure = Budget | FlatCurve | InvalidObservation | Cancelled | LowConfidence deriving (Show, Read)

data RefusalReason
  = PositionOutOfBounds
  | AttemptTravelLimit
  | SessionTravelLimit
  | ObservationLimit
  | FrameLimit
  | SessionAttemptLimit
  deriving (Show)

refusalText :: RefusalReason -> String
refusalText PositionOutOfBounds = "position-out-of-bounds"
refusalText AttemptTravelLimit = "attempt-travel-limit"
refusalText SessionTravelLimit = "session-travel-limit"
refusalText ObservationLimit = "observation-limit"
refusalText FrameLimit = "frame-limit"
refusalText SessionAttemptLimit = "session-attempt-limit"

data UncertainReason = AdapterStart | AdapterExit | AdapterTimeout | MalformedReply deriving (Show)

uncertainText :: UncertainReason -> String
uncertainText AdapterStart = "adapter-start"
uncertainText AdapterExit = "adapter-exit"
uncertainText AdapterTimeout = "adapter-timeout"
uncertainText MalformedReply = "malformed-reply"

data Outcome
  = Focused Position Integer
  | Failed Failure
  | Refused RefusalReason
  | Uncertain UncertainReason
  | NotRun

data OutcomeKind = FocusedKind | FailedKind | RefusedKind | UncertainKind | NotRunKind deriving (Eq, Enum, Bounded)

outcomeKind :: Outcome -> OutcomeKind
outcomeKind (Focused _ _) = FocusedKind
outcomeKind (Failed _) = FailedKind
outcomeKind (Refused _) = RefusedKind
outcomeKind (Uncertain _) = UncertainKind
outcomeKind NotRun = NotRunKind

kindText :: OutcomeKind -> String
kindText FocusedKind = "focused"
kindText FailedKind = "failed"
kindText RefusedKind = "refused"
kindText UncertainKind = "uncertain-reply"
kindText NotRunKind = "not-run"

outcomeReason :: Outcome -> Maybe String
outcomeReason (Failed failure) = Just (show failure)
outcomeReason (Refused reason) = Just (refusalText reason)
outcomeReason (Uncertain reason) = Just (uncertainText reason)
outcomeReason _ = Nothing

data Stop = Complete | StoppedByRefusal RefusalReason | StoppedByUncertainReply

stopText :: Stop -> String
stopText Complete = "complete"
stopText (StoppedByRefusal reason) = refusalText reason
stopText StoppedByUncertainReply = "uncertain-reply"

data AttemptRecord = AttemptRecord
  { recordAttempt :: PlannedAttempt
  , recordOutcome :: Outcome
  , recordObservations :: Int
  , recordFrames :: Int
  , recordStaging :: Integer
  , recordTravel :: Integer
  }

data Halt = HaltRefused RefusalReason | HaltUncertain UncertainReason deriving (Show)

data Abort = Abort Halt Int Int Integer deriving (Show)
instance Exception Abort

maxUnits :: Integer
maxUnits = 1000000000000

maxSeed :: Integer
maxSeed = 18446744073709551615

countValue :: Count -> Int
countValue (Count value) = value

travelValue :: Travel -> Integer
travelValue (Travel value) = value

unPosition :: Position -> Integer
unPosition (Position value) = value

optimumValue :: Optimum -> Integer
optimumValue (Optimum value) = value

sessionText :: SessionId -> String
sessionText (SessionId value) = value

sceneText :: SceneId -> String
sceneText (SceneId value) = value

-- | Run one bounded batch from SPEC to a new OUTPUT file.
runBatch :: FilePath -> FilePath -> FilePath -> IO ()
runBatch binary specPath outputPath = do
  bytes <- readRegular (1024 * 1024) specPath
  spec <- parseSpec bytes
  scenes <- forM (specScenes spec) $ \sceneSpec -> do
    curve <- loadCurve =<< resolveCurve specPath (sceneCurvePath sceneSpec)
    starts <- startPositions curve (specStartCount spec) (specMargin spec)
    pure (Scene sceneSpec curve starts)
  validatePoints spec scenes
  let planned = planAttempts spec scenes
  exists <- doesPathExist outputPath
  ensure (not exists) "output path already exists"
  let digest = sha256 bytes
  bracket (openBinaryFile outputPath WriteMode) hClose $ \handle -> do
    BC.hPutStrLn handle (encodeCanonical (headerValue spec digest (length planned)))
    (records, stopped) <- execute binary spec planned
    forM_ records (BC.hPutStrLn handle . encodeCanonical . attemptValue spec)
    BC.hPutStrLn handle (encodeCanonical (footerValue records stopped))

resolveCurve :: FilePath -> FilePath -> IO FilePath
resolveCurve specPath curvePath
  | isRelative curvePath = do
      let beside = takeDirectory specPath </> curvePath
      exists <- doesPathExist beside
      pure (if exists then beside else curvePath)
  | otherwise = pure curvePath

-- Spec parsing --------------------------------------------------------------

validId :: String -> Bool
validId text = not (null text) && length text <= 64 && all allowed text
  where
    allowed character = isAsciiLower character || isDigit character || character == '-'

checkedId :: String -> String -> IO String
checkedId label value = do
  ensure (validId value) (label ++ ": expected 1..64 characters from [a-z0-9-]")
  pure value

integerField :: Value -> String -> Integer -> Integer -> String -> IO Integer
integerField value key low high label = integer (get value key) low high (label ++ "." ++ key)

textField :: Value -> String -> String -> IO String
textField value key label = do
  let text = str (get value key)
  ensure (not (null text)) (label ++ "." ++ key ++ ": non-empty string required")
  pure text

parseSpec :: B.ByteString -> IO BatchSpec
parseSpec bytes = do
  value <- either failH pure (decodeStrict bytes)
  fields value "schema origin session seed scenes pair starts stage_offset_units directions repeats limits" "spec"
  ensure (str (get value "schema") == "af-batch-v1") "spec.schema: unsupported schema"
  ensure (str (get value "origin") == "synthetic") "spec.origin: must be synthetic"
  session <- SessionId <$> (checkedId "spec.session" =<< textField value "session" "spec")
  seedValue <- integerField value "seed" 0 maxSeed "spec"
  scenes <- parseScenes (list (get value "scenes"))
  pair <- parsePair (get value "pair")
  (startCount, margin) <- parseStarts (get value "starts")
  offsetValue <- integerField value "stage_offset_units" 1 maxUnits "spec"
  directions <- parseDirections (list (get value "directions"))
  repeatValue <- integerField value "repeats" 1 8 "spec"
  limits <- parseLimits (get value "limits")
  pure BatchSpec
    { specSession = session
    , specSeed = Seed (fromInteger seedValue)
    , specScenes = scenes
    , specPair = pair
    , specStartCount = startCount
    , specMargin = margin
    , specStageOffset = Travel offsetValue
    , specDirections = directions
    , specRepeats = Count (fromInteger repeatValue)
    , specLimits = limits
    }

parseScenes :: [Value] -> IO [SceneSpec]
parseScenes values = do
  ensure (not (null values) && length values <= 16) "spec.scenes: expected 1..16 scenes"
  scenes <- forM values parseScene
  let identifiers = map (sceneText . sceneId) scenes
  ensure (length (nub identifiers) == length identifiers) "spec.scenes: duplicate scene id"
  pure scenes

parseScene :: Value -> IO SceneSpec
parseScene value = do
  fields value "id curve" "scene"
  sceneIdentifier <- SceneId <$> (checkedId "scene.id" =<< textField value "id" "scene")
  curvePath <- textField value "curve" "scene"
  pure (SceneSpec sceneIdentifier curvePath)

parsePair :: Value -> IO PairSpec
parsePair value = do
  fields value "baseline candidate" "pair"
  baseline <- maybe (failH "pair.baseline: unsupported candidate") pure (parseCandidate (str (get value "baseline")))
  candidate <- maybe (failH "pair.candidate: unsupported candidate") pure (parseCandidate (str (get value "candidate")))
  ensure (baseline /= candidate) "pair: baseline and candidate must differ"
  pure (PairSpec baseline candidate)

parseStarts :: Value -> IO (Count, Integer)
parseStarts value = do
  fields value "count margin_units" "starts"
  startCount <- integerField value "count" 1 16 "starts"
  margin <- integerField value "margin_units" 1 maxUnits "starts"
  pure (Count (fromInteger startCount), margin)

parseDirections :: [Value] -> IO [Direction]
parseDirections values = do
  ensure (not (null values)) "spec.directions: at least one direction required"
  directions <- forM values $ \value ->
    maybe (failH "spec.directions: expected from-low or from-high") pure (parseDirection (str value))
  ensure (length (nub directions) == length directions) "spec.directions: duplicate direction"
  pure directions

parseLimits :: Value -> IO Limits
parseLimits value = do
  fields value "min_position max_position max_attempt_travel max_attempt_observations max_attempt_frames max_session_attempts max_session_travel" "limits"
  minPosition <- integerField value "min_position" 0 65535 "limits"
  maxPosition <- integerField value "max_position" 0 65535 "limits"
  ensure (minPosition < maxPosition) "limits: min_position must be below max_position"
  attemptTravel <- integerField value "max_attempt_travel" 0 maxUnits "limits"
  observations <- integerField value "max_attempt_observations" 0 64 "limits"
  frames <- integerField value "max_attempt_frames" 0 256 "limits"
  sessionAttempts <- integerField value "max_session_attempts" 0 maxUnits "limits"
  sessionTravel <- integerField value "max_session_travel" 0 maxUnits "limits"
  pure Limits
    { limitMinPosition = Position minPosition
    , limitMaxPosition = Position maxPosition
    , limitAttemptTravel = Travel attemptTravel
    , limitAttemptObservations = Count (fromInteger observations)
    , limitAttemptFrames = Count (fromInteger frames)
    , limitSessionAttempts = Count (fromInteger sessionAttempts)
    , limitSessionTravel = Travel sessionTravel
    }

-- Curves and starts ---------------------------------------------------------

loadCurve :: FilePath -> IO Curve
loadCurve path = do
  rows <- map words . lines . BC.unpack <$> readRegularWith (pure ()) False (128 * 1024) path
  case rows of
    ["synthetic", _name, optimumText, initialText] : values -> do
      optimum <- Position <$> number optimumText
      initial <- Position <$> number initialText
      points <- mapM point values
      let positions = map fst points
      case positions of
        low : remaining -> do
          let high = foldl max low remaining
          ensure (length points >= 3 && length points <= 4096 && low == Position 0
            && high >= Position 125 && high <= Position 65535
            && and (zipWith (<) positions remaining)
            && optimum >= low && optimum <= high
            && initial >= low && initial <= high)
            "unsupported focus curve bounds"
          pure (Curve (Optimum (unPosition optimum)) low high points)
        [] -> failH "empty focus curve"
    _ -> failH "expected tagged synthetic curve"
  where
    point [positionText, scoreText] = do
      position <- Position <$> number positionText
      score <- number scoreText
      ensure (position >= Position 0 && position <= Position 65535 && score >= 0 && score <= 1000000) "curve domain"
      pure (position, score)
    point _ = failH "expected position and score"
    number text = maybe (failH "invalid curve integer") pure (readMaybe text)

interpolate :: [(Position, Integer)] -> Position -> Maybe Integer
interpolate ((Position x, y) : rest@((Position x', y') : _)) target@(Position p)
  | x <= p && p <= x' = Just (y + ((y' - y) * (p - x)) `quot` (x' - x))
  | otherwise = interpolate rest target
interpolate _ _ = Nothing

startPositions :: Curve -> Count -> Integer -> IO [Position]
startPositions curve (Count startCount) margin = do
  let low = unPosition (curveLow curve)
      high = unPosition (curveHigh curve)
      lo = low + margin
      hi = high - margin
  ensure (lo <= hi && lo > low && hi < high) "starts: margin leaves no strictly interior start band"
  pure $ if startCount == 1
    then [Position ((lo + hi) `div` 2)]
    else [Position (lo + (fromIntegral index * (hi - lo)) `div` fromIntegral (startCount - 1)) | index <- [0 .. startCount - 1]]

stagingPoint :: Travel -> Direction -> Position -> Position
stagingPoint (Travel offset) FromLow (Position start) = Position (start - offset)
stagingPoint (Travel offset) FromHigh (Position start) = Position (start + offset)

validatePoints :: BatchSpec -> [Scene] -> IO ()
validatePoints spec scenes = forM_ scenes $ \scene ->
  forM_ (loadedStarts scene) $ \start ->
    forM_ (specDirections spec) $ \direction -> do
      let limits = specLimits spec
          staging = stagingPoint (specStageOffset spec) direction start
      ensure (inside limits start) "spec: start position outside limits"
      ensure (inside limits staging) "spec: staging point outside limits"
  where
    inside limits (Position position) =
      unPosition (limitMinPosition limits) <= position && position <= unPosition (limitMaxPosition limits)

-- Planning ------------------------------------------------------------------

splitmix :: Word64 -> (Word64, Word64)
splitmix state =
  let state' = state + 0x9E3779B97F4A7C15
      z1 = (state' `xor` (state' `shiftR` 30)) * 0xBF58476D1CE4E5B9
      z2 = (z1 `xor` (z1 `shiftR` 27)) * 0x94D049BB133111EB
  in (z2 `xor` (z2 `shiftR` 31), state')

shufflePairs :: Seed -> [PairPlan] -> ([PairPlan], Word64)
shufflePairs (Seed seedValue) pairs = go vector (V.length vector - 1) seedValue
  where
    vector = V.fromList pairs
    go values index state
      | index <= 0 = (V.toList values, state)
      | otherwise =
          let (draw, state') = splitmix state
              target = fromIntegral (draw `mod` fromIntegral (index + 1))
              swapped = values V.// [(index, values V.! target), (target, values V.! index)]
          in go swapped (index - 1) state'

orderPairs :: Word64 -> [PairPlan] -> [(PairPlan, Policy)]
orderPairs state pairs = snd (mapAccumL step state pairs)
  where
    step current pair =
      let (draw, next) = splitmix current
          first = if draw `mod` 2 == 0 then BaselinePolicy else CandidatePolicy
      in (next, (pair, first))

expandPairs :: [(PairPlan, Policy)] -> [PlannedAttempt]
expandPairs = concat . snd . mapAccumL step 1
  where
    step sequenceNumber (pair, first) =
      ( sequenceNumber + 2
      , [ PlannedAttempt pair first 1 sequenceNumber
        , PlannedAttempt pair (otherPolicy first) 2 (sequenceNumber + 1)
        ]
      )

planAttempts :: BatchSpec -> [Scene] -> [PlannedAttempt]
planAttempts spec scenes = expandPairs (orderPairs state shuffled)
  where
    pairs =
      [ PairPlan scene startIndex start direction repeatIndex
      | scene <- scenes
      , (startIndex, start) <- zip [0 ..] (loadedStarts scene)
      , direction <- specDirections spec
      , repeatIndex <- [0 .. countValue (specRepeats spec) - 1]
      ]
    (shuffled, state) = shufflePairs (specSeed spec) pairs

-- Execution -----------------------------------------------------------------

execute :: FilePath -> BatchSpec -> [PlannedAttempt] -> IO ([AttemptRecord], Stop)
execute binary spec planned = go 0 0 planned []
  where
    limits = specLimits spec
    offset = travelValue (specStageOffset spec)
    maxAttempts = countValue (limitSessionAttempts limits)
    maxSessionTravel = travelValue (limitSessionTravel limits)
    maxAttemptTravel = travelValue (limitAttemptTravel limits)
    go _attempts _travel [] accumulated = pure (reverse accumulated, Complete)
    go attempts travel (plannedAttempt : rest) accumulated
      | attempts >= maxAttempts = refuseBefore SessionAttemptLimit
      | travel + offset > maxSessionTravel = refuseBefore SessionTravelLimit
      | offset > maxAttemptTravel = refuseBefore AttemptTravelLimit
      | otherwise = do
          record <- runAttempt binary spec travel plannedAttempt
          case recordOutcome record of
            Refused reason -> stop record (StoppedByRefusal reason)
            Uncertain _ -> stop record StoppedByUncertainReply
            _ -> go (attempts + 1) (travel + recordTravel record) rest (record : accumulated)
      where
        refuseBefore reason = stop (unstarted plannedAttempt (Refused reason)) (StoppedByRefusal reason)
        stop record stopped = pure (reverse accumulated ++ record : map (`unstarted` NotRun) rest, stopped)

unstarted :: PlannedAttempt -> Outcome -> AttemptRecord
unstarted plannedAttempt outcome = AttemptRecord
  { recordAttempt = plannedAttempt
  , recordOutcome = outcome
  , recordObservations = 0
  , recordFrames = 0
  , recordStaging = 0
  , recordTravel = 0
  }

data LoopEnv = LoopEnv
  { envInput :: Handle
  , envOutput :: Handle
  , envCurve :: Curve
  , envLimits :: Limits
  , envSessionBase :: Integer
  , envStaging :: Integer
  , envProgress :: IORef (Int, Int, Integer)
  , envPlanned :: PlannedAttempt
  }

runAttempt :: FilePath -> BatchSpec -> Integer -> PlannedAttempt -> IO AttemptRecord
runAttempt binary spec sessionBase plannedAttempt = do
  let pair = attemptPair plannedAttempt
      curve = loadedCurve (planScene pair)
      start = planStart pair
      offset = travelValue (specStageOffset spec)
      candidate = policyName (specPair spec) (attemptPolicy plannedAttempt)
  opened <- try (createProcess (proc binary []) { std_in = CreatePipe, std_out = CreatePipe })
    :: IO (Either IOException (Maybe Handle, Maybe Handle, Maybe Handle, ProcessHandle))
  case opened of
    Left (_ :: IOException) -> pure (uncertainRecord plannedAttempt offset 0 0 offset AdapterStart)
    Right (Just input, Just output, _, process) ->
      bracket (pure (input, output, process)) closeProcess $ \(handlesInput, handlesOutput, handlesProcess) -> do
        let config = unwords
              [ "CANDIDATE2"
              , candidateText candidate
              , show (unPosition (curveHigh curve))
              , show (unPosition start)
              ]
        written <- try (hPutStrLn handlesInput config >> hFlush handlesInput) :: IO (Either IOException ())
        case written of
          Left (_ :: IOException) -> pure (uncertainRecord plannedAttempt offset 0 0 offset AdapterStart)
          Right () -> do
            progress <- newIORef (0 :: Int, 0 :: Int, offset)
            let environment = LoopEnv
                  { envInput = handlesInput
                  , envOutput = handlesOutput
                  , envCurve = curve
                  , envLimits = specLimits spec
                  , envSessionBase = sessionBase
                  , envStaging = offset
                  , envProgress = progress
                  , envPlanned = plannedAttempt
                  }
            outcome <- timeout 30000000 (try (loop environment start 0 0 offset) :: IO (Either Abort AttemptRecord))
            case outcome of
              Nothing -> do
                (observations, frames, travel) <- readIORef progress
                pure (uncertainRecord plannedAttempt offset observations frames travel AdapterTimeout)
              Just (Left failure) -> pure (abortRecord plannedAttempt offset failure)
              Just (Right record) -> do
                _ <- try (hClose handlesInput) :: IO (Either IOException ())
                status <- try (waitForProcess handlesProcess) :: IO (Either IOException ExitCode)
                case status of
                  Right ExitSuccess -> pure record
                  _ -> pure (uncertainRecord plannedAttempt offset (recordObservations record) (recordFrames record) (recordTravel record) AdapterExit)
    Right _ -> pure (uncertainRecord plannedAttempt offset 0 0 offset AdapterStart)

closeProcess :: (Handle, Handle, ProcessHandle) -> IO ()
closeProcess (input, output, process) = do
  _ <- try (terminateProcess process) :: IO (Either IOException ())
  _ <- try (waitForProcess process) :: IO (Either IOException ExitCode)
  _ <- try (hClose input) :: IO (Either IOException ())
  _ <- try (hClose output) :: IO (Either IOException ())
  pure ()

policyName :: PairSpec -> Policy -> Candidate
policyName pair BaselinePolicy = pairBaseline pair
policyName pair CandidatePolicy = pairCandidate pair

abort :: Halt -> Int -> Int -> Integer -> IO a
abort halt observations frames travel = throwIO (Abort halt observations frames travel)

malformed :: Int -> Int -> Integer -> IO a
malformed = abort (HaltUncertain MalformedReply)

readLineOr :: Handle -> Int -> Int -> Integer -> IO String
readLineOr handle observations frames travel =
  hGetLine handle `catch` \(_ :: IOException) -> abort (HaltUncertain AdapterExit) observations frames travel

writeLineOr :: Handle -> String -> Int -> Int -> Integer -> IO ()
writeLineOr handle text observations frames travel =
  (hPutStrLn handle text >> hFlush handle)
    `catch` \(_ :: IOException) -> abort (HaltUncertain AdapterExit) observations frames travel

parsePosition :: String -> Int -> Int -> Integer -> IO Position
parsePosition text observations frames travel = case readMaybe text of
  Just value | value >= 0 && value <= 65535 -> pure (Position value)
  _ -> malformed observations frames travel

parseReported :: String -> Int -> Int -> Integer -> IO Integer
parseReported text observations frames travel = case readMaybe text of
  Just value | value >= 0 -> pure value
  _ -> malformed observations frames travel

loop :: LoopEnv -> Position -> Int -> Int -> Integer -> IO AttemptRecord
loop environment previous observations frames attemptTravel = do
  line <- readLineOr (envOutput environment) observations frames attemptTravel
  case words line of
    ["OBSERVE", _, positionText] -> do
      let limits = envLimits environment
      when (observations >= countValue (limitAttemptObservations limits))
        (abort (HaltRefused ObservationLimit) observations frames attemptTravel)
      when (frames >= countValue (limitAttemptFrames limits))
        (abort (HaltRefused FrameLimit) observations frames attemptTravel)
      position <- parsePosition positionText observations frames attemptTravel
      checkBounds environment position observations frames attemptTravel
      move <- checkTravel environment previous position attemptTravel observations frames
      score <- maybe (malformed observations frames attemptTravel) pure
        (interpolate (curvePoints (envCurve environment)) position)
      writeLineOr (envInput environment) (show score) observations frames (attemptTravel + move)
      let observations' = observations + 1
          frames' = frames + 1
          travel' = attemptTravel + move
      writeIORef (envProgress environment) (observations', frames', travel')
      loop environment position observations' frames' travel'
    ["WAIT_FRAME", _, positionText] -> do
      let limits = envLimits environment
      when (frames >= countValue (limitAttemptFrames limits))
        (abort (HaltRefused FrameLimit) observations frames attemptTravel)
      position <- parsePosition positionText observations frames attemptTravel
      checkBounds environment position observations frames attemptTravel
      when (unPosition position > unPosition (curveHigh (envCurve environment)))
        (malformed observations frames attemptTravel)
      move <- checkTravel environment previous position attemptTravel observations frames
      writeLineOr (envInput environment) "FRAME" observations frames (attemptTravel + move)
      let frames' = frames + 1
          travel' = attemptTravel + move
      writeIORef (envProgress environment) (observations, frames', travel')
      loop environment position observations frames' travel'
    ["FINISH", positionText, samplesText] -> do
      position <- parsePosition positionText observations frames attemptTravel
      reported <- parseReported samplesText observations frames attemptTravel
      unless (reported == fromIntegral observations && position == previous)
        (malformed observations frames attemptTravel)
      pure AttemptRecord
        { recordAttempt = envPlanned environment
        , recordOutcome = Focused position (abs (unPosition position - optimumValue (curveOptimum (envCurve environment))))
        , recordObservations = observations
        , recordFrames = frames
        , recordStaging = envStaging environment
        , recordTravel = attemptTravel
        }
    ["FAIL", reasonText, samplesText] -> do
      reported <- parseReported samplesText observations frames attemptTravel
      unless (reported == fromIntegral observations)
        (malformed observations frames attemptTravel)
      failure <- maybe (malformed observations frames attemptTravel) pure (readMaybe reasonText :: Maybe Failure)
      pure AttemptRecord
        { recordAttempt = envPlanned environment
        , recordOutcome = Failed failure
        , recordObservations = observations
        , recordFrames = frames
        , recordStaging = envStaging environment
        , recordTravel = attemptTravel
        }
    _ -> malformed observations frames attemptTravel

checkBounds :: LoopEnv -> Position -> Int -> Int -> Integer -> IO ()
checkBounds environment position observations frames travel =
  unless (unPosition (limitMinPosition limits) <= value && value <= unPosition (limitMaxPosition limits))
    (abort (HaltRefused PositionOutOfBounds) observations frames travel)
  where
    limits = envLimits environment
    value = unPosition position

checkTravel :: LoopEnv -> Position -> Position -> Integer -> Int -> Int -> IO Integer
checkTravel environment previous position attemptTravel observations frames = do
  let limits = envLimits environment
      move = abs (unPosition position - unPosition previous)
      attemptTotal = attemptTravel + move
      sessionTotal = envSessionBase environment + attemptTotal
  when (attemptTotal > travelValue (limitAttemptTravel limits))
    (abort (HaltRefused AttemptTravelLimit) observations frames attemptTravel)
  when (sessionTotal > travelValue (limitSessionTravel limits))
    (abort (HaltRefused SessionTravelLimit) observations frames attemptTravel)
  pure move

uncertainRecord :: PlannedAttempt -> Integer -> Int -> Int -> Integer -> UncertainReason -> AttemptRecord
uncertainRecord plannedAttempt staging observations frames travel reason = AttemptRecord
  { recordAttempt = plannedAttempt
  , recordOutcome = Uncertain reason
  , recordObservations = observations
  , recordFrames = frames
  , recordStaging = staging
  , recordTravel = travel
  }

abortRecord :: PlannedAttempt -> Integer -> Abort -> AttemptRecord
abortRecord plannedAttempt staging (Abort halt observations frames travel) = AttemptRecord
  { recordAttempt = plannedAttempt
  , recordOutcome = case halt of
      HaltRefused reason -> Refused reason
      HaltUncertain reason -> Uncertain reason
  , recordObservations = observations
  , recordFrames = frames
  , recordStaging = staging
  , recordTravel = travel
  }

-- Output --------------------------------------------------------------------

headerValue :: BatchSpec -> String -> Int -> Value
headerValue spec digest plannedCount = obj
  [ ("record", s "header")
  , ("schema", s "af-batch-run-v1")
  , ("origin", s "synthetic")
  , ("spec_sha256", s digest)
  , ("seed", n (toInteger seedValue))
  , ("planned_attempts", n (fromIntegral plannedCount))
  , ("pair", obj [("baseline", s (candidateText (pairBaseline pair))), ("candidate", s (candidateText (pairCandidate pair)))])
  ]
  where
    pair = specPair spec
    Seed seedValue = specSeed spec

attemptValue :: BatchSpec -> AttemptRecord -> Value
attemptValue spec record = obj
  [ ("record", s "attempt")
  , ("attempt_id", s (attemptId spec plannedAttempt))
  , ("scene", s (sceneText (sceneId (loadedSceneSpec (planScene pair)))))
  , ("start_index", n (fromIntegral (planStartIndex pair)))
  , ("start_position", n (unPosition (planStart pair)))
  , ("direction", s (directionText (planDirection pair)))
  , ("repeat", n (fromIntegral (planRepeat pair)))
  , ("policy", s (candidateText (policyName (specPair spec) (attemptPolicy plannedAttempt))))
  , ("order_slot", n (fromIntegral (attemptSlot plannedAttempt)))
  , ("outcome", s (kindText (outcomeKind outcome)))
  , ("reason", maybe Null s (outcomeReason outcome))
  , ("final_position", focused (n . unPosition . fst))
  , ("final_position_error", focused (n . snd))
  , ("observations", n (fromIntegral (recordObservations record)))
  , ("frames", n (fromIntegral (recordFrames record)))
  , ("staging_travel", n (recordStaging record))
  , ("total_travel", n (recordTravel record))
  ]
  where
    plannedAttempt = recordAttempt record
    pair = attemptPair plannedAttempt
    outcome = recordOutcome record
    focused render = case outcome of
      Focused position positionError -> render (position, positionError)
      _ -> Null

attemptId :: BatchSpec -> PlannedAttempt -> String
attemptId spec plannedAttempt = intercalate "/"
  [ sessionText (specSession spec)
  , sceneText (sceneId (loadedSceneSpec (planScene pair)))
  , "s" ++ show (planStartIndex pair)
  , directionText (planDirection pair)
  , "r" ++ show (planRepeat pair)
  , candidateText (policyName (specPair spec) (attemptPolicy plannedAttempt))
  , pad 6 (show (attemptSequence plannedAttempt))
  ]
  where
    pair = attemptPair plannedAttempt

pad :: Int -> String -> String
pad width text = replicate (max 0 (width - length text)) '0' ++ text

footerValue :: [AttemptRecord] -> Stop -> Value
footerValue records stopped = obj
  [ ("record", s "footer")
  , ("counts", obj [(kindText kind, n (count kind)) | kind <- [minBound .. maxBound]])
  , ("session_travel", n (sum (map recordTravel records)))
  , ("stop_reason", s (stopText stopped))
  ]
  where
    count kind = fromIntegral (length (filter ((== kind) . outcomeKind . recordOutcome) records))
