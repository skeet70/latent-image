-- | Decodes the witness lamp channel (`replacement/witness/src/channel.rs`) from timed lamp levels: video frames or
-- the store times of a device-store log. Each frame is clocked on its own, from its sync and data runs, so frames at
-- different half-bit lengths (W0) decode in one pass; a frame cut short yields the words that arrived whole.
module Replacement.Witness.Decode
  ( Sample (..)
  , Run (..)
  , Decoded (..)
  , Frame (..)
  , Kind (..)
  , runsOf
  , storeRuns
  , framesOf
  , calibrationWord
  , calibrationOf
  , storeLevel
  , samplesOfStores
  , parseSamples
  ) where

import Data.Bits (popCount, shiftL, shiftR, testBit, (.|.))
import Data.List (minimumBy, sort)
import Data.Maybe (listToMaybe)
import Data.Ord (comparing)
import Data.Word (Word32)

-- | The lamp's level at a time in seconds.
data Sample = Sample {sampleTime :: !Double, sampleLit :: !Bool} deriving (Eq, Show)

-- | A run of one level: start and length in seconds. `runOpen` marks the first and last run, whose true extent the
-- samples do not bound.
data Run = Run {runLit :: !Bool, runStart :: !Double, runLength :: !Double, runOpen :: !Bool} deriving (Eq, Show)

-- | A word and whether its parity bit matched.
data Decoded = Decoded {decodedValue :: !Word32, decodedParity :: !Bool} deriving (Eq, Show)

data Kind = Status | Fault | Nested | Calibration deriving (Eq, Show)

-- | A frame's sync time, half-bit length in seconds, whole words, and whether it ended before a sync.
data Frame = Frame {frameTime :: !Double, frameUnit :: !Double, frameWords :: ![Decoded], frameCut :: !Bool, frameKind :: !Kind}
  deriving (Eq, Show)

calibrationWord :: Word32
calibrationWord = 0xa55ac33c

-- | Runs of equal level; each boundary lies midway between the two samples that differ.
runsOf :: [Sample] -> [Run]
runsOf = runsWith (\lastTime firstTime -> (lastTime + firstTime) / 2)

-- | Runs of a store log: each level holds from the store that set it until the next store that changed it.
storeRuns :: [(Double, Word32)] -> [Run]
storeRuns = runsWith (\_ firstTime -> firstTime) . samplesOfStores

runsWith :: (Double -> Double -> Double) -> [Sample] -> [Run]
runsWith edge samples = zipWith3 run [0 :: Int ..] groups boundaries
  where
    groups = groupLevels samples
    edges = zipWith (\(_, _, lastTime) (_, firstTime, _) -> edge lastTime firstTime) groups (drop 1 groups)
    boundaries = case (groups, reverse groups) of
      ((_, firstTime, _) : _, (_, _, lastTime) : _) -> zip (firstTime : edges) (edges ++ [lastTime])
      _ -> []
    final = length groups - 1
    run index (lit, _, _) (start, end) = Run lit start (end - start) (index == 0 || index == final)

-- | Level, first and last sample time of each group of equal levels.
groupLevels :: [Sample] -> [(Bool, Double, Double)]
groupLevels [] = []
groupLevels (s : rest) =
  let (same, other) = span ((== sampleLit s) . sampleLit) rest
   in (sampleLit s, sampleTime s, sampleTime (last (s : same))) : groupLevels other

-- | Whether a run of `x` half-bits is data: Manchester only has to tell one half-bit from two, so a data run is any
-- run from 0.4 up to 2.5 half-bits, one below 1.5 and two above.
onGrid :: Double -> Bool
onGrid x = x >= 0.4 && x < 2.5

halfBits :: Double -> Int
halfBits x = if x < 1.5 then 1 else 2

-- | Every frame: a lit run of at least three half-bits and a dark one of three or four, then data runs of one or
-- two half-bits until a run that fits neither.
framesOf :: [Run] -> [Frame]
framesOf (lit : dark : rest)
  | runLit lit && not (runLit dark) && not (runOpen dark), Just (frame, remaining) <- frameAt lit dark rest = frame : framesOf remaining
framesOf (_ : rest) = framesOf rest
framesOf [] = []

frameAt :: Run -> Run -> [Run] -> Maybe (Frame, [Run])
frameAt lit dark rest = do
  let probe = map runLength (take 24 (takeWhile (not . runOpen) rest))
      fromSync = [runLength dark / 3, runLength dark / 4] ++ [(runLength lit + runLength dark) / k | not (runOpen lit), k <- [6, 7, 8]]
      -- The probe's median run is one or two half-bits.
      median = sort probe !! (length probe `div` 2)
      fromProbe = [median, median / 2]
      misfit u = sum [min 1 (distance (x / u)) ^ (2 :: Int) | x <- probe] / fromIntegral (max 1 (length probe))
      distance x = min (abs (x - 1)) (abs (x - 2))
  guard' (length probe >= 4)
  let first = minimumBy (comparing misfit) (fromSync ++ fromProbe)
  guard' (misfit first < 0.05)
  let (body, after) = span (\r -> not (runOpen r) && onGrid (runLength r / first)) rest
      counts = [halfBits (runLength r / first) | r <- body]
      unit = sum (map runLength body) / fromIntegral (max 1 (sum counts))
      darkUnits = round (runLength dark / unit) :: Int
      litOk = runOpen lit || runLength lit / unit >= 2.5
  guard' (litOk && darkUnits >= 3 && darkUnits <= 4)
  let slots = replicate (darkUnits - 3) False ++ concat (zipWith replicate counts (map runLit body))
      (closing, endsInSync) = case after of
        next : _ | not (runOpen next) && runLength next / unit >= 2.5 -> ([runLit next], runLit next)
        next : _ | runOpen next -> ([runLit next], False)
        _ -> ([], False)
      choose = listToMaybe [s | extra <- [closing, []], let s = slots ++ extra, length s `mod` 66 == 0] 
      chosen = maybe slots id choose
      (bits, broken) = pairs chosen
      decoded = map decodeWord (chunks bits)
      cut = broken || not endsInSync || length bits `mod` 33 /= 0
  guard' (not (null decoded))
  pure (Frame (runStart dark) unit decoded cut (kindOf decoded), after)
  where
    guard' ok = if ok then Just () else Nothing
    pairs (True : False : more) = let (bs, broken) = pairs more in (True : bs, broken)
    pairs (False : True : more) = let (bs, broken) = pairs more in (False : bs, broken)
    pairs [] = ([], False)
    pairs [_] = ([], False)
    pairs _ = ([], True)
    chunks bs = if length bs < 33 then [] else take 33 bs : chunks (drop 33 bs)
    decodeWord bs =
      let value = foldl (\acc bit -> acc `shiftL` 1 .|. (if bit then 1 else 0)) 0 (take 32 bs) :: Word32
          parity = drop 32 bs == [odd (popCount value)]
       in Decoded value parity

kindOf :: [Decoded] -> Kind
kindOf [Decoded w _] | w == calibrationWord = Calibration
kindOf ws@(Decoded first _ : _)
  | length ws == 5 && first `shiftR` 24 == 0xfa = Fault
  | length ws == 5 && first `shiftR` 24 == 0xfb = Nested
kindOf _ = Status

-- | W0's frames: each one's half-bit length in seconds and whether its word arrived with parity.
calibrationOf :: [Frame] -> [(Double, Bool)]
calibrationOf frames = [(frameUnit f, all decodedParity (frameWords f)) | f <- frames, frameKind f == Calibration]

-- | The lamp level a mask-write store to `0xfff893c0` leaves, given the level before it: pin 2 is driven when mask
-- bit 18 is set and is lit at data bit 2 clear.
storeLevel :: Bool -> Word32 -> Bool
storeLevel before value
  | testBit value 18 = not (testBit value 2)
  | otherwise = before

-- | Samples at each store's time (seconds), starting dark.
samplesOfStores :: [(Double, Word32)] -> [Sample]
samplesOfStores = go False
  where
    go _ [] = []
    go before ((t, v) : rest) = let lit = storeLevel before v in Sample t lit : go lit rest

-- | Lines "SECONDS LEVEL".
parseSamples :: String -> Either String [Sample]
parseSamples = traverse line . filter (not . null . words) . lines
  where
    line l = case words l of
      [t, v] | [(time, "")] <- reads t, v `elem` ["0", "1"] -> Right (Sample time (v == "1"))
      _ -> Left ("bad sample line: " ++ l)
