-- | witness-rate-table SCENARIOS WORK RESULT: runs the encoder's eight streaming scenarios at half-bits of 5, 6, 8
-- and 10 ticks into WORK, records each with the camera model at tick-to-frame rate offsets of -4 % to +4 %, three
-- exposures, a linear and a gamma 2.2 response, 8 ms timestamp jitter and three seeds, decodes it with refit and with
-- raw timestamps, and writes RESULT/rate-table.md and one row per decode in RESULT/rows.tsv.
module Main (main) where

import Data.List (intercalate, isPrefixOf)
import Data.Word (Word64)
import Replacement.Witness.Camera
import Replacement.Witness.Decode
import Replacement.Witness.Scenario
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs)
import System.Exit (die)
import System.FilePath ((</>))
import System.Process (callProcess)
import Text.Printf (printf)

halves :: [Int]
halves = [5, 6, 8, 10]

names :: [String]
names = ["healthy", "panic-held-lock", "fatal-svc", "data-abort", "nested-fault", "core1-fault", "core1-record-only", "tick-stopped"]

offsets :: [Double]
offsets = map (/ 100) [-4 .. 4]

exposures :: [Double]
exposures = [1 / 30, 1 / 60, 0.005]

responses :: [(String, Double)]
responses = [("linear", 1), ("gamma 2.2", 2.2)]

seeds :: [Word64]
seeds = [1, 2, 3]

readings :: [(String, Reading)]
readings = [("refit", defaultReading), ("raw", defaultReading {readingRefit = False})]

data Row = Row
  { rowHalf :: !Int
  , rowName :: !String
  , rowOffset :: !Double
  , rowExposure :: !Double
  , rowResponse :: !String
  , rowReading :: !String
  , rowSeed :: !Word64
  , rowParity :: !Int
  -- ^ Words of stream and fault frames whose parity failed.
  , rowFalse :: !Int
  -- ^ Stream and fault frames that passed parity but are no prefix of an encoder frame.
  , rowMissed :: !Int
  -- ^ Encoder frames not decoded (`missedFrames`).
  , rowUnit :: !Bool
  -- ^ The stream unit within 2 % of the true half-bit as the camera sees it.
  , rowTick :: !(Maybe Double)
  -- ^ W0's tick over the true tick as the camera sees it, minus 1.
  , rowCalibrated :: ![Int]
  -- ^ W0's half-bits in ticks that decoded with parity.
  }

main :: IO ()
main = do
  args <- getArgs
  (binary, work, result) <- case args of
    [b, w, r] -> pure (b, w, r)
    _ -> die "usage: witness-rate-table SCENARIOS WORK RESULT"
  createDirectoryIfMissing True work
  createDirectoryIfMissing True result
  callProcess binary (work : map show halves)
  scenarios <- sequence [(\s -> (h, n, s)) <$> load (work </> show h) n | h <- halves, n <- names]
  let rows = [decode h n s o e g r seed | (h, n, s) <- scenarios, o <- offsets, e <- exposures, g <- responses, r <- readings, seed <- seeds]
  writeFile (result </> "rows.tsv") (unlines (header : map tsv rows))
  let report = table rows
  writeFile (result </> "rate-table.md") report
  putStr report

decode :: Int -> String -> Scenario -> Double -> Double -> (String, Double) -> (String, Reading) -> Word64 -> Row
decode h n s offset exposure (response, gamma) (label, reading) seed =
  Row h n offset exposure response label seed parity false missed unitOk tickError calibrated
  where
    camera = Camera 30 offset exposure 0.008 gamma (seed * 1000003 + fromIntegral h * 7919 + fromIntegral (length n))
    frames = decodeVideo reading (record camera (levelsOfStores (stores s)))
    seen = modelTick * (1 + offset)
    streamed = [f | f <- frames, frameKind f /= Calibration]
    parity = length [d | f <- streamed, d <- frameWords f, not (decodedParity d)]
    false = length [f | f <- streamed, all decodedParity (frameWords f), not (any (values f `isPrefixOf`) (expected s))]
    missed = missedFrames (expected s) frames
    unitOk = maybe False (\u -> abs (u / (fromIntegral h * seen) - 1) < 0.02) (streamUnit frames)
    tickError = (\t -> t / seen - 1) <$> tickOf frames
    calibrated = [round (u / seen) | (u, True) <- calibrationOf frames]

header :: String
header = intercalate "\t" ["half", "scenario", "offset", "exposure_ms", "response", "timestamps", "seed", "parity_errors", "false_frames", "missed_frames", "unit_ok", "tick_error", "w0_decoded"]

tsv :: Row -> String
tsv r =
  intercalate
    "\t"
    [ show (rowHalf r), rowName r, printf "%.2f" (rowOffset r), printf "%.1f" (1000 * rowExposure r), rowResponse r, rowReading r, show (rowSeed r)
    , show (rowParity r), show (rowFalse r), show (rowMissed r), show (rowUnit r), maybe "-" (printf "%.5f") (rowTick r)
    , intercalate "," (map show (rowCalibrated r))
    ]

data Tally = Tally {runs, parityRuns, parityWords, falseTotal, missedTotal, unitFailures :: !Int}

tally :: [Row] -> Tally
tally = foldl' add (Tally 0 0 0 0 0 0)
  where
    add t r =
      Tally (runs t + 1) (parityRuns t + fromEnum (rowParity r > 0)) (parityWords t + rowParity r) (falseTotal t + rowFalse r)
        (missedTotal t + rowMissed r) (unitFailures t + fromEnum (not (rowUnit r)))

-- | Rows of one camera condition.
condition :: Double -> String -> String -> Row -> Bool
condition e g l r = rowExposure r == e && rowResponse r == g && rowReading r == l

conditions :: [(Double, String, String)]
conditions = [(e, g, l) | (g, _) <- responses, e <- exposures, (l, _) <- readings]

table :: [Row] -> String
table rows =
  unlines $
    [ "# Witness rate table"
    , ""
    , printf "Camera model: 30 fps nominal, tick-to-frame rate offsets %s %%, exposures %s ms, timestamps jittered uniformly within 8 ms, seeds %s; encoder ticks of %.4f ms. Each cell sums the %d scenarios at every offset and seed."
        (unwords (map (printf "%+.0f" . (* 100)) offsets)) (unwords (map (printf "%.1f" . (* 1000)) exposures)) (unwords (map show seeds)) (1000 * modelTick) (length names)
    , ""
    , "## Rates that decode across offsets"
    , ""
    , "A rate decodes when every decode at every offset and seed has no parity error, no false frame and no missed frame."
    , ""
    ]
      ++ [ printf "- %s response, %.1f ms exposure, %s timestamps: %s" g (1000 * e) l (clean e g l)
         | (e, g, l) <- conditions
         ]
      ++ [ ""
         , "## Stream and fault frames"
         , ""
         , "| half-bit (ticks) | response | exposure (ms) | timestamps | decodes | decodes with a parity error | parity-error words | false frames | missed frames | unit misses |"
         , "|---|---|---|---|---|---|---|---|---|---|"
         ]
      ++ [ let t = tally [r | r <- rows, rowHalf r == h, condition e g l r]
            in printf "| %d | %s | %.1f | %s | %d | %d | %d | %d | %d | %d |" h g (1000 * e) l (runs t) (parityRuns t) (parityWords t) (falseTotal t) (missedTotal t) (unitFailures t)
         | h <- halves, (e, g, l) <- conditions
         ]
      ++ [ ""
         , "## Parity-error words by offset, refit timestamps"
         , ""
         , "| half-bit (ticks) | response | exposure (ms) | " ++ intercalate " | " (map (printf "%+.0f %%" . (* 100)) offsets) ++ " |"
         , "|---|---|---|" ++ concatMap (const "---|") offsets
         ]
      ++ [ printf "| %d | %s | %.1f | " h g (1000 * e)
            ++ intercalate " | " [show (parityWords (tally [r | r <- rows, rowHalf r == h, condition e g "refit" r, rowOffset r == o])) | o <- offsets]
            ++ " |"
         | h <- halves, (g, _) <- responses, e <- exposures
         ]
      ++ [ ""
         , "## W0 in the healthy scenario"
         , ""
         , "W0 always sends at 5, 6, 8 and 10 ticks; these rows pool the healthy scenario's decodes at every stream half-bit."
         , ""
         , "| response | exposure (ms) | timestamps | decodes | 5 decoded | 6 decoded | 8 decoded | 10 decoded | tick resolved | worst tick error |"
         , "|---|---|---|---|---|---|---|---|---|---|"
         ]
      ++ [ let hs = [r | r <- rows, rowName r == "healthy", condition e g l r]
               errors = [abs x | Just x <- map rowTick hs]
            in printf "| %s | %.1f | %s | %d | %s | %d | %s |" g (1000 * e) l (length hs)
                 (intercalate " | " [show (length (filter ((w `elem`) . rowCalibrated) hs)) | w <- halves])
                 (length errors)
                 (if null errors then "-" else printf "%.3f %%" (100 * maximum errors) :: String)
         | (e, g, l) <- conditions
         ]
  where
    clean e g l = case [h | h <- halves, let t = tally [r | r <- rows, rowHalf r == h, condition e g l r], parityWords t == 0, falseTotal t == 0, missedTotal t == 0] of
      [] -> "none"
      hs -> intercalate ", " (map show hs) ++ " ticks"
