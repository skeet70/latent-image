-- | guard-windows plan OUT_PLAN
--   guard-windows decode READ_RAM_DIR
--
-- `decode` prints each guard's requests and refusals for every pass of a `camera read-ram` output directory, and exits 1
-- when a pass shows a refusal or lacks a window.
module Main (main) where

import Control.Monad (forM, unless)
import Data.Aeson (encode, object, (.=))
import Data.Aeson.Key (fromString)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (nub, sort)
import Data.Word (Word32)
import Numeric (showHex)
import Replacement.RootTask.GuardWindows
import Replacement.RootTask.NandGuards (Guard (..), backupGuard, nandGuards)
import System.Directory (doesFileExist, listDirectory)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = getArgs >>= \args -> case args of
  ["plan", out] -> BL.writeFile out (encode (object [fromString "windows" .= [object
    [fromString "index" .= (index :: Int), fromString "address" .= ("0x" ++ digits (windowAddress w)), fromString "length" .= windowBytes w, fromString "purpose" .= windowPurpose w]
    | (index, w) <- zip [0 ..] guardWindows]]))
  ["decode", directory] -> do
    files <- listDirectory (directory </> "ram")
    let passes = nub (sort [take 3 file | file <- files, drop 3 (take 4 file) == "-"])
    clean <- forM passes $ \pass -> do
      windows <- forM guardWindows $ \w -> do
        let path = directory </> "ram" </> (pass ++ "-" ++ digits (windowAddress w) ++ ".bin")
        present <- doesFileExist path
        if present then B.readFile path else pure B.empty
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

digits :: Word32 -> String
digits value = let text = showHex value "" in replicate (8 - length text) '0' ++ text
