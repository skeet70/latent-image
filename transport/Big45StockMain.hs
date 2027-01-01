module Main where

import Control.Exception (SomeException, catch, displayException)
import Control.Monad (unless)
import FujiAF.Big45Stock (EpochSeconds(..), Mode(..), productionPaths, runStock)
import System.Directory (canonicalizePath)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.IO (hPutStrLn, stderr)
import Text.Read (readMaybe)

usage :: String
usage = "big45-stock ROOT OFFLINE_CHECKER pre ON_EPOCH RESULT | ROOT OFFLINE_CHECKER post ON_EPOCH PRE_RESULT IMAGE_READ|none RESULT"

parseEpoch :: String -> Maybe EpochSeconds
parseEpoch text = do
  seconds <- readMaybe text
  if seconds > 0 then Just (EpochSeconds seconds) else Nothing

main :: IO ()
main = (getArgs >>= run) `catch` \(exception :: SomeException) -> do
  hPutStrLn stderr ("big45-stock: " ++ displayException exception)
  exitFailure

run :: [String] -> IO ()
run ["--help"] = putStrLn usage
run [root, offline, "pre", epoch, result] = case parseEpoch epoch of
  Just on -> execute root offline (Pre on) result
  Nothing -> badArgs
run [root, offline, "post", epoch, before, image, result] = case parseEpoch epoch of
  Just on -> execute root offline (Post on before (if image == "none" then Nothing else Just image)) result
  Nothing -> badArgs
run _ = badArgs

badArgs :: IO ()
badArgs = hPutStrLn stderr usage >> exitFailure

execute :: FilePath -> FilePath -> Mode -> FilePath -> IO ()
execute root offline mode result = do
  runResult <- lookupEnv "XM1_RUN_RESULT"
  unless (runResult == Just result) $
    hPutStrLn stderr "big45-stock: RESULT must equal XM1_RUN_RESULT" >> exitFailure
  actualRoot <- canonicalizePath root
  validatorRoot <- canonicalizePath "/var/home/murph/Code/latent-image"
  unless (actualRoot == validatorRoot) $
    hPutStrLn stderr "big45-stock: inherited validators require the main checkout" >> exitFailure
  runStock (productionPaths root offline result) mode
