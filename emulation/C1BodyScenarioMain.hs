{-# LANGUAGE OverloadedStrings #-}
-- | Writes C1's declared body-state scenario: the run document carrying the stock-made backup state with lens detect
-- deasserted, and a manifest naming every element, its value, its source and the digests of the inputs a route boots
-- with it.
module Main (main) where

import Control.Monad (when)
import Data.Maybe (fromMaybe)
import Data.Aeson (Value (..), eitherDecodeFileStrict, encode, encodeFile, object, (.=))
import qualified Data.ByteString.Lazy as BL
import Emulation.BodyScenario
import FujiModPaths (fujimodRun)
import System.Directory (createDirectory, doesPathExist)
import System.Environment (getArgs)
import System.Exit (die)
import System.FilePath ((</>))
import System.Process (readProcess)

usage :: String
usage = "usage: c1-body-scenario --backup BACKUP.json --nand NAND --card CARD --output NEW_DIRECTORY [--run RUN_DOCUMENT]\n\
  \       c1-body-scenario --carry BACKUP.json --run SESSION_RUN_DOCUMENT --output NEW_DIRECTORY\n\
  \BACKUP and NAND are the RAM-push bridge's backup-export and nand-export after stock's first start (the scenario's\n\
  \make run); CARD is the SD card image. Writes run.json (RUN_DOCUMENT, default the canonical FujiMod X-M1 one, with\n\
  \the backup state and lens detect deasserted) and scenario.json. Boot routes with run.json as the run document,\n\
  \NAND as --committed-nand with --programmed-settings, and CARD as --sd-card-image.\n\
  \--carry writes a continuation's run.json: SESSION_RUN_DOCUMENT, the run document a session booted with, holding\n\
  \the companion as that session's backup-export left it (every register, boot status included, and the clock\n\
  \counter), and carried.json with those values and the inputs' digests. Host-only."

data Options = Options {output, backup, carry, nand, card, run :: Maybe FilePath}

parse :: Options -> [String] -> Either String Options
parse options [] = Right options
parse options ("--output" : value : rest) = parse options {output = Just value} rest
parse options ("--backup" : value : rest) = parse options {backup = Just value} rest
parse options ("--carry" : value : rest) = parse options {carry = Just value} rest
parse options ("--nand" : value : rest) = parse options {nand = Just value} rest
parse options ("--card" : value : rest) = parse options {card = Just value} rest
parse options ("--run" : value : rest) = parse options {run = Just value} rest
parse _ _ = Left usage

sha256 :: FilePath -> IO String
sha256 path = take 64 <$> readProcess "sha256sum" ["--", path] ""

-- | The continuation's run document and carried.json.
carried :: FilePath -> FilePath -> FilePath -> IO ()
carried backupPath session directory = do
  exported <- either die pure . parseBackup =<< either die pure =<< eitherDecodeFileStrict backupPath
  document <- either die pure =<< eitherDecodeFileStrict session
  continuation <- either die pure (carriedRunDocument exported document)
  createDirectory directory
  let runPath = directory </> "run.json"
  encodeFile runPath (continuation :: Value)
  digests <- traverse (\(role, path) -> (\digest -> object ["role" .= (role :: String), "path" .= path, "sha256" .= digest]) <$> sha256 path)
    [("session run document", session), ("backup export", backupPath), ("continuation run document", runPath)]
  BL.writeFile (directory </> "carried.json") (encode (object
    [ "schema" .= (1 :: Int)
    , "header" .= backupHeader exported
    , "header_valid" .= headerValid (backupHeader exported)
    , "date_set" .= dateSet (backupHeader exported)
    , "boot_status" .= [value | (0x60, value) <- backupRegisters exported]
    , "clock_seconds" .= backupSeconds exported
    , "inputs" .= digests
    ]) <> "\n")
  putStrLn ("c1-body-scenario: " ++ runPath)

main :: IO ()
main = do
  options <- either die pure . parse (Options Nothing Nothing Nothing Nothing Nothing Nothing) =<< getArgs
  let required field = maybe (die usage) pure (field options)
  directory <- required output
  exists <- doesPathExist directory
  when exists (die (directory ++ " exists"))
  case carry options of
    Just backupPath -> do
      session <- required run
      carried backupPath session directory
    Nothing -> assemble options (fromMaybe fujimodRun (run options)) directory

assemble :: Options -> FilePath -> FilePath -> IO ()
assemble options canonicalPath directory = do
  let required field = maybe (die usage) pure (field options)
  backupPath <- required backup
  nandPath <- required nand
  cardPath <- required card
  exported <- either die pure . parseBackup =<< either die pure =<< eitherDecodeFileStrict backupPath
  when (not (dateSet (backupHeader exported))) (die "the backup header's date-set flag is clear: stock's date screen was not answered")
  canonical <- either die pure =<< eitherDecodeFileStrict canonicalPath
  scenario <- either die pure (c1BodyRunDocument exported canonical)
  createDirectory directory
  let runPath = directory </> "run.json"
  encodeFile runPath (scenario :: Value)
  digests <- traverse (\(role, path) -> (\digest -> object ["role" .= (role :: String), "path" .= path, "sha256" .= digest]) <$> sha256 path)
    [("canonical run document", canonicalPath), ("scenario run document", runPath), ("backup export", backupPath)
    , ("settings NAND", nandPath), ("SD card", cardPath)]
  let element (Element name value provenance) = object
        ([ "element" .= name, "value" .= value ] ++ case provenance of
          BodyRead record -> ["source" .= ("body-B read" :: String), "evidence" .= record]
          EmulatorDerived how -> ["source" .= ("emulator-derived" :: String), "evidence" .= how]
          Assumption why -> ["source" .= ("assumption" :: String), "evidence" .= why])
  BL.writeFile (directory </> "scenario.json") (encode (object
    [ "schema" .= (1 :: Int)
    , "scenario" .= ("c1-body-b" :: String)
    , "elements" .= map element (scenarioElements exported)
    , "inputs" .= digests
    ]) <> "\n")
  putStrLn ("c1-body-scenario: " ++ runPath)
