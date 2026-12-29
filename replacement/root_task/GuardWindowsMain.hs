-- | guard-windows plan OUT_PLAN
--   guard-windows decode READ_RAM_DIR
--
-- `decode` prints each guard's requests and refusals for every pass of a `camera read-ram` output directory, and exits 1
-- when a pass shows a refusal or lacks a window.
module Main (main) where

import Control.Monad (forM, unless)
import Data.Aeson (encode)
import qualified Data.ByteString.Lazy as BL
import Numeric (showHex)
import Replacement.RootTask.GuardWindows
import Replacement.RootTask.NandGuards (Guard (..), backupGuard, nandGuards)
import Replacement.RootTask.ReadRam (loadPasses, planJson)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = getArgs >>= \args -> case args of
  ["plan", out] -> BL.writeFile out (encode (planJson guardWindows))
  ["decode", directory] -> do
    passes <- loadPasses guardWindows directory
    clean <- forM passes $ \(pass, windows) -> do
      putStrLn ("pass " ++ pass ++ ":")
      either (\problem -> False <$ putStrLn ("  " ++ problem)) (\reading -> (refusedCount reading == Exactly 0) <$ report reading) (readGuards windows)
    unless (not (null clean) && and clean) exitFailure
  _ -> hPutStrLn stderr "usage: guard-windows plan OUT_PLAN | decode READ_RAM_DIR" >> exitFailure

report :: GuardReading -> IO ()
report reading = do
  mapM_ row (requestsByCore reading)
  mapM_ (\l -> putStrLn ("  last refusal: " ++ nameOf (lastIndex l) ++ ", field 0x" ++ showHex (lastField l) "" ++ ", caller 0x" ++ showHex (lastCaller l) "" ++ ", core " ++ show (lastCore l))) (lastRefusal reading)
  mapM_ call (recordedCalls reading)
  where
    row (index, a, b)
      | a + b == 0 = pure ()
      | otherwise = putStrLn ("  " ++ nameOf index ++ ": " ++ show (a + b) ++ " requests (core 0 " ++ show a ++ ", core 1 " ++ show b ++ "), "
          ++ (if index == guardIndex backupGuard then shown (refusedBackup reading) else show (a + b)) ++ " refused")
    call c = putStrLn ("  tick " ++ show (callClock c) ++ " core " ++ show (callCore c) ++ ": " ++ nameOf (callIndex c) ++ " from 0x" ++ showHex (callFrom c) ""
      ++ maybe ", admitted" (\(offset, bytes) -> ", refused, offset 0x" ++ showHex offset "" ++ " length " ++ show bytes) (callRefused c))
    shown (Exactly n) = show n
    shown (AtLeast n) = "at least " ++ show n
    nameOf index = case [guardName guard' | guard' <- nandGuards ++ [backupGuard], guardIndex guard' == index] of
      title : _ -> title
      [] -> "guard " ++ show index
