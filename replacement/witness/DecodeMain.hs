-- | witness-decode [--exposure SECONDS] [--raw-times] SAMPLES | witness-decode --stores STORES.jsonl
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
-- fields; a bounded wait's frame, the helper check's and a K-form status frame are followed by their words' names and values), then W0's frames, the stream's half-bit length and the tick length.
{-# LANGUAGE LambdaCase #-}

module Main (main) where

import Numeric (showHex)
import Replacement.Witness.Camera (Camera (..), record)
import Replacement.Witness.Decode
import Replacement.Witness.HeldLoops (heldLoopAt, heldLoopTable)
import Replacement.Witness.HelperCheck (checkFields)
import Replacement.Witness.Scenario (readStores)
import System.Environment (getArgs)
import System.Exit (die)
import Text.Printf (printf)

main :: IO ()
main = do
  args <- getArgs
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
  mapM_ (frame tick kept) frames
  mapM_ (\(u, ok) -> printf "calibration %.1f ms %s\n" (1000 * u) (if ok then "ok" else "parity")) (calibrationOf frames)
  putStrLn (maybe "unit none" (printf "unit %.2f ms" . (* 1000)) unit)
  putStrLn (maybe "tick unresolved" (printf "tick %.3f ms" . (* 1000)) tick)
  where
    options reading = \case
      "--exposure" : seconds : rest | [(e, "")] <- reads seconds -> options reading {readingExposure = Just e} rest
      "--raw-times" : rest -> options reading {readingRefit = False} rest
      [path] -> Right (reading, path)
      _ -> Left "usage: witness-decode [--exposure SECONDS] [--raw-times] SAMPLES | witness-decode --stores STORES.jsonl"
    frame tick kept f =
      putStrLn
        ( printf "frame %.3f %.1fms" (frameTime f) (1000 * frameUnit f)
            ++ maybe "" (\t -> printf " %dt" (round (frameUnit f / t) :: Int)) tick
            ++ ' ' : show (frameKind f)
            ++ (if frameCut f then " cut" else "")
            ++ (if f `elem` kept then "" else " off")
            ++ concatMap (\d -> ' ' : hex8 (decodedValue d) ++ (if decodedParity d then "" else "!")) (frameWords f)
            ++ code f
            ++ named f
        )
    code f = case frameWords f of
      Decoded w True : rest | frameKind f `elem` [Fault, Nested] ->
        let c = faultCode w
            pcs = [pc | Decoded pc True <- take 1 rest]
            -- The code word's task is the one core 1 ran, which did not panic.
            core1Task = if null [() | pc <- pcs, Just (RootPanic _) <- [softwareFault c pc]] then "task" else "core 1's task"
         in printf " (%s %d class %d core %d unit 0x%02x line %d)" core1Task (codeTask c) (codeClass c) (codeCore c) (codeUnit c) (codeLine c)
              ++ concatMap (saved c) pcs
              ++ maybe "" (\loop -> " held loop 0x" ++ showHex loop "" ++ " if the image's held_loop_table is 0x" ++ showHex heldLoopTable "") (heldLoopAt (codeUnit c) (codeLine c))
      _ -> ""
    saved c pc = case softwareFault c pc of
      Just (Core1Thumb at) -> printf " core 1 ran Thumb code at 0x%08x" at
      Just (RootPanic at) -> printf " Root panicked in a task, call before 0x%08x" at
      Nothing -> let (at, thumb) = trappedAt (codeClass c) pc in printf " at 0x%08x%s" at (if thumb then " Thumb" else "")
    named f = case frameKind f of
      Waiting -> fieldText waitFields f
      HelperCheck -> fieldText checkFields f
      Status | length (frameWords f) > 16 -> fieldText statusFields f
      _ -> ""
    -- Fields up to the first word that failed its parity.
    fieldText fields f = concatMap (\(name, value) -> "\n  " ++ name ++ ": " ++ value) (fields (map decodedValue (takeWhile decodedParity (frameWords f))))
    hex8 w = let h = showHex w "" in replicate (8 - length h) '0' ++ h
