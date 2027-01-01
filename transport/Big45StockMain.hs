module Main where

import Control.Exception (SomeException, catch, displayException)
import Control.Monad (unless)
import FujiAF.Big45Stock (EpochSeconds(..), Mode(..), Notice(..), OperatorCommand(..), productionPaths, runStock)
import System.Directory (canonicalizePath)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.IO (hFlush, hPutStrLn, stderr)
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
  hPutStrLn stderr "Owner: enforce the packet's emergency cuts and the ON + 12-minute hard limit even if this terminal stalls. Never reattach without SITTING_CLOSED and a new go."
  hPutStrLn stderr "Commands: finish (after normal checks and observations), freeze (screen/key failure with grant open), abort, cut-done (only after physically cutting power)."
  hFlush stderr
  runStock (productionPaths actualRoot offline result) mode readOperator showNotice

readOperator :: IO OperatorCommand
readOperator = do
  command <- getLine
  case command of
    "finish" -> pure Finish
    "freeze" -> pure Freeze
    "abort" -> pure Abort
    "cut-done" -> pure CutReported
    _ -> hPutStrLn stderr "Unknown command; use finish, freeze, abort, or cut-done." >> readOperator

showNotice :: Notice -> IO ()
showNotice notice = do
  hPutStrLn stderr $ case notice of
    StockPassed -> "STOCK_CHECKS_PASSED: keep USB attached; continue only with the reviewed stock observations."
    FreezeStarted -> "FREEZE_ATTEMPT: one pinned read-ram; do not wait past the cut deadline."
    CutRequired reason -> "CUT SUPPLY NOW (do not use the switch). " ++ reason ++ ". Enter cut-done once power is cut, then unplug USB."
    CutAcknowledged -> "OWNER_REPORTED_SUPPLY_CUT"
    GroupGone -> "READER_GROUP_GONE"
    AttachBlocked -> "ATTACH_BLOCKED: no new attachment; report this stop."
    SittingClosed -> "SITTING_CLOSED: owner reported cut, USB clear, reader group gone. This is not a camera verdict or a go."
  hFlush stderr
