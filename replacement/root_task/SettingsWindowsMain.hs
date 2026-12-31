-- | settings-windows plan OUT_PLAN
--   settings-windows check OWNED_DIR STOCK_DIR STOCK_DIR...
--
-- `check` reads `camera read-ram` output directories, one per boot, and exits 1 when an owned byte differs from a value
-- every stock pass agrees on.
module Main (main) where

import Control.Monad (forM_, unless)
import Data.Aeson (encode)
import qualified Data.ByteString.Lazy as BL
import Numeric (showHex)
import Replacement.RootTask.ReadRam
import Replacement.RootTask.SettingsWindows
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)

main :: IO ()
main = getArgs >>= \args -> case args of
  ["plan", out] -> BL.writeFile out (encode (planJson (comparedWindows ++ ownedWindows)))
  "check" : owned : stock@(_ : _ : _) -> do
    ownedPasses <- load owned
    stockPasses <- mapM load stock
    (masked, differences) <- either (\problem -> hPutStrLn stderr problem >> exitFailure) pure (compareSettings stockPasses ownedPasses)
    putStrLn (show masked ++ " bytes left out, " ++ show (length differences) ++ " differ")
    forM_ differences $ \d -> putStrLn ("  0x" ++ digits (differenceAddress d) ++ ": stock " ++ showHex (stockByte d) "" ++ ", owned " ++ showHex (ownedByte d) "")
    unless (null differences) exitFailure
  _ -> hPutStrLn stderr "usage: settings-windows plan OUT_PLAN | check OWNED_DIR STOCK_DIR STOCK_DIR..." >> exitFailure
  where load = fmap (map snd) . loadPasses comparedWindows
