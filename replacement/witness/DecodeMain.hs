-- | witness-decode SAMPLES | witness-decode --stores STORES.jsonl
--
-- SAMPLES holds lines "SECONDS LEVEL" (1 lit). STORES is FujiMod's raw device-store log for 0xfff893c0 (one JSON
-- object per line with hex "value" and "window" [instr_lo, instr_hi, tick_lo, tick_hi], board ticks at 12 MHz).
-- Prints each frame (sync time, half-bit length, kind, whether cut, each word with "!" after a parity failure), then
-- W0's frames and the fastest half-bit whose word arrived with parity.
module Main (main) where

import Data.Aeson ((.:))
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.Types as J
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.Witness.Decode
import System.Environment (getArgs)
import System.Exit (die)
import Text.Printf (printf)

main :: IO ()
main = do
  args <- getArgs
  runs <- case args of
    ["--stores", path] -> storeRuns <$> readStores path
    [path] -> runsOf <$> (either die pure . parseSamples =<< readFile path)
    _ -> die "usage: witness-decode SAMPLES | witness-decode --stores STORES.jsonl"
  let frames = framesOf runs
  mapM_ frame frames
  let calibration = calibrationOf frames
  mapM_ (\(unit, ok) -> printf "calibration %.1f ms %s\n" (1000 * unit) (if ok then "ok" else "parity")) calibration
  case [unit | (unit, True) <- calibration] of
    [] -> putStrLn "calibration none"
    units -> printf "fastest %.1f ms\n" (1000 * minimum units)
  where
    frame f =
      putStrLn
        ( printf "frame %.3f %.1fms %s%s" (frameTime f) (1000 * frameUnit f) (show (frameKind f)) (if frameCut f then " cut" else "")
            ++ concatMap (\d -> ' ' : hex8 (decodedValue d) ++ (if decodedParity d then "" else "!")) (frameWords f)
        )
    hex8 w = let h = showHex w "" in replicate (8 - length h) '0' ++ h

readStores :: FilePath -> IO [(Double, Word32)]
readStores path = do
  text <- C.readFile path
  traverse row (filter (not . C.null) (C.lines text))
  where
    row line = either die pure (J.eitherDecode (L.fromStrict line) >>= J.parseEither store)
    store = J.withObject "store" $ \o -> do
      value <- hexWord =<< o .: K.fromString "value"
      window <- o .: K.fromString "window" :: J.Parser [Integer]
      case window of
        [_, _, tickLo, _] -> pure (fromIntegral tickLo / 12.0e6, value)
        _ -> fail "window is not four counts"
    hexWord :: String -> J.Parser Word32
    hexWord ('0' : 'x' : digits) | [(v, "")] <- readHex digits = pure v
    hexWord other = fail ("not a hex word: " ++ other)
