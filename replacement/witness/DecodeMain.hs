-- | witness-decode [--form c1 [--panics BANK_LOOPS MANIFEST]] ..., where ... is one of the three forms below. A frame
-- does not name its form; `--form c1` names the C1 form's refusal words (17 and 18), which are otherwise printed as
-- words only. `--panics` names an owned panic's site from C1T's `bank-loops.tsv` and its image's `manifest.json`.
--
-- witness-decode [--exposure SECONDS] [--raw-times] SAMPLES | witness-decode --stores STORES.jsonl
--   | witness-decode --camera SCALE STORES.jsonl
--
-- SAMPLES holds lines "SECONDS LEVEL", one per video frame, LEVEL the lamp's lit share of the frame's exposure from 0
-- to 1. Without `--exposure` the exposure is estimated; `--raw-times` keeps the timestamps as given instead of
-- refitting them to a steady frame clock. STORES is FujiMod's raw device-store log for 0xfff893c0. `--camera` films
-- the stores' lamp, with their times multiplied by SCALE, through the camera model (30 fps, whole-frame exposure,
-- timestamps jittered within 8 ms) and decodes the video.
--
-- Prints each frame (sync time, half-bit length, half-bit in ticks once W0 gave the tick, kind, whether cut, whether
-- off the stream's half-bit length, each word with "!" after a parity failure, and for a fault frame its code word's
-- fields), then W0's frames, the stream's half-bit length and the tick length.
{-# LANGUAGE LambdaCase #-}

module Main (main) where

import Data.Aeson ((.:))
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.Types as J
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.Witness.Camera (Camera (..), record)
import Replacement.Witness.Decode
import Replacement.Witness.Scenario (readStores)
import System.Environment (getArgs)
import System.Exit (die)
import Text.Printf (printf)

-- | Bank self-loops by address, with their functions, and loader panic sites by thunk address.
data Panics = Panics {bankLoops :: [(Word32, String)], loaderSites :: [(Word32, Word32)]}

readPanics :: FilePath -> FilePath -> IO Panics
readPanics bankPath manifestPath = do
  rows <- filter ((/= "#") . take 1) . lines <$> readFile bankPath
  manifest <- either die pure =<< J.eitherDecodeFileStrict manifestPath
  either die pure (Panics <$> traverse bankRow rows <*> J.parseEither (J.withObject "manifest" (\o -> o .: K.fromString "thunks" >>= traverse thunk)) manifest)
  where
    bankRow row = case words row of
      at : function : _ -> (,) <$> hex at <*> pure function
      _ -> Left ("bad bank row: " ++ row)
    thunk = J.withObject "thunk" $ \o -> (,) <$> (address =<< o .: K.fromString "thunk") <*> (address =<< o .: K.fromString "site")
    address = \case
      '0' : 'x' : digits -> either fail pure (hex digits)
      other -> fail ("not a hex address: " ++ other)
    hex digits = case readHex digits of
      [(value, "")] -> Right value
      _ -> Left ("not hex: " ++ digits)

main :: IO ()
main = do
  (c1, panics, args) <- form =<< getArgs
  frames <- case args of
    ["--stores", path] -> framesOf . storeRuns <$> readStores path
    ["--camera", scale, path] | [(k, "")] <- reads scale, k > (0 :: Double) -> do
      stores <- readStores path
      let camera = Camera 30 0 (1 / 30) 0.008 1 1
      pure (decodeVideo defaultReading (record camera (levelsOfStores [(k * t, v) | (t, v) <- stores])))
    _ -> do
      (reading, path) <- either die pure (options defaultReading args)
      samples <- either die pure . parseSamples =<< readFile path
      pure (framesOf (videoRuns reading samples))
  let unit = streamUnit frames
      tick = tickOf frames
      kept = maybe frames (`onStream` frames) unit
  mapM_ (frame c1 panics tick kept) frames
  mapM_ (\(u, ok) -> printf "calibration %.1f ms %s\n" (1000 * u) (if ok then "ok" else "parity")) (calibrationOf frames)
  putStrLn (maybe "unit none" (printf "unit %.2f ms" . (* 1000)) unit)
  putStrLn (maybe "tick unresolved" (printf "tick %.3f ms" . (* 1000)) tick)
  where
    form = \case
      "--form" : "c1" : "--panics" : bank : manifest : rest -> (\p -> (True, Just p, rest)) <$> readPanics bank manifest
      "--form" : "c1" : rest -> pure (True, Nothing, rest)
      rest -> pure (False, Nothing, rest)
    options reading = \case
      "--exposure" : seconds : rest | [(e, "")] <- reads seconds -> options reading {readingExposure = Just e} rest
      "--raw-times" : rest -> options reading {readingRefit = False} rest
      [path] -> Right (reading, path)
      _ -> Left "usage: witness-decode [--exposure SECONDS] [--raw-times] SAMPLES | witness-decode --stores STORES.jsonl"
    frame c1 panics tick kept f =
      putStrLn
        ( printf "frame %.3f %.1fms" (frameTime f) (1000 * frameUnit f)
            ++ maybe "" (\t -> printf " %dt" (round (frameUnit f / t) :: Int)) tick
            ++ ' ' : show (frameKind f)
            ++ (if frameCut f then " cut" else "")
            ++ (if f `elem` kept then "" else " off")
            ++ concatMap (\d -> ' ' : hex8 (decodedValue d) ++ (if decodedParity d then "" else "!")) (frameWords f)
            ++ code f
            ++ maybe "" (site f) panics
            ++ guard c1 f
        )
    code f = case frameWords f of
      Decoded w True : _ | frameKind f `elem` [Fault, Nested] ->
        let c = faultCode w
         in printf " (task %d class %d core %d unit 0x%02x line %d)" (codeTask c) (codeClass c) (codeCore c) (codeUnit c) (codeLine c)
      _ -> ""
    site f panics = case frameWords f of
      Decoded w True : Decoded pc True : _ | frameKind f `elem` [Fault, Nested] -> case panicSite (faultCode w) pc of
        Just (BankLoop at) -> maybe (missing "bank" at) (printf " (bank panic at 0x%s in %s)" (hex8 at)) (lookup at (bankLoops panics))
        Just (LoaderThunk at) -> maybe (missing "loader thunk" at) (printf " (loader panic at 0x%s)" . hex8) (lookup at (loaderSites panics))
        Nothing -> ""
      _ -> ""
    missing :: String -> Word32 -> String
    missing table at = printf " (0x%s is not in the %s table)" (hex8 at) table
    guard c1 f
      | frameKind f /= Status = ""
      | otherwise = sender (frameWords f) ++ refusedBit (frameWords f) ++ if c1 then refusal (drop 16 (frameWords f)) else ""
    sender = \case
      Decoded w True : _ | sentByCore1 w -> " (sent by core 1" ++ (if core0TickStopped w then ", core 0's tick stopped)" else ")")
      _ -> ""
    refusedBit = \case
      Decoded w True : _ | guardRefused w -> " (guard refused)"
      _ -> ""
    refusal = \case
      Decoded w True : rest ->
        let r = refusalOf w (case rest of Decoded v True : _ -> v; _ -> 0)
         in printf " (start status 0x%02x, backup requests %d of 3%s)" (startStatus r) (backupRequests r) (maybe "" call (refusedCall r))
      _ -> ""
    call (entry, core, field, caller) =
      printf ", last refusal entry %d core %d field %s caller %s" entry core (maybe "unknown" (("0x" ++) . (`showHex` "")) field)
        (if caller == 0 then "unread" else "0x" ++ hex8 caller) :: String
    hex8 w = let h = showHex w "" in replicate (8 - length h) '0' ++ h
