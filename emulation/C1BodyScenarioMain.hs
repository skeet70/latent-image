{-# LANGUAGE OverloadedStrings #-}
-- | Writes C1's declared body-state scenario: the run document carrying the stock-made backup state with lens detect
-- deasserted, and a manifest naming every element, its value, its source and the digests of the inputs a route boots
-- with it.
module Main (main) where

import Control.Monad (when)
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
  \  [--session-card] [--control-header]\n\
  \BACKUP and NAND are the RAM-push bridge's backup-export and nand-export after stock's first start (the scenario's\n\
  \make run); CARD is the SD card image, the camera session's own image with --session-card. Writes run.json\n\
  \(RUN_DOCUMENT, default the canonical FujiMod X-M1 one, with body B's backup header, or the make run's with\n\
  \--control-header, the rest of the backup state and lens detect deasserted) and scenario.json. Boot routes with\n\
  \run.json as the run document, NAND as --committed-nand with --programmed-settings, and CARD as --sd-card-image.\n\
  \Host-only."

data Options = Options {output, backup, nand, card :: Maybe FilePath, run :: FilePath, sessionCard, control :: Bool}

parse :: Options -> [String] -> Either String Options
parse options [] = Right options
parse options ("--output" : value : rest) = parse options {output = Just value} rest
parse options ("--backup" : value : rest) = parse options {backup = Just value} rest
parse options ("--nand" : value : rest) = parse options {nand = Just value} rest
parse options ("--card" : value : rest) = parse options {card = Just value} rest
parse options ("--run" : value : rest) = parse options {run = value} rest
parse options ("--session-card" : rest) = parse options {sessionCard = True} rest
parse options ("--control-header" : rest) = parse options {control = True} rest
parse _ _ = Left usage

sha256 :: FilePath -> IO String
sha256 path = take 64 <$> readProcess "sha256sum" ["--", path] ""

main :: IO ()
main = do
  options <- either die pure . parse (Options Nothing Nothing Nothing Nothing fujimodRun False False) =<< getArgs
  let header = if control options then StockMadeHeader else BodyBHeader
      cardElement
        | sessionCard options = (cardPath' ++ " (SHA-256 under inputs)", Identity "the camera session's own SD image")
        | otherwise = (cardPath' ++ " (SHA-256 under inputs)", Assumption "stands in for the camera session's SD image until that image is built")
      cardPath' = maybe "" id (card options)
  let required field = maybe (die usage) pure (field options)
  directory <- required output
  backupPath <- required backup
  nandPath <- required nand
  cardPath <- required card
  exists <- doesPathExist directory
  when exists (die (directory ++ " exists"))
  exported <- either die pure . parseBackup =<< either die pure =<< eitherDecodeFileStrict backupPath
  when (not (dateSet (backupHeader exported))) (die "the backup header's date-set flag is clear: stock's date screen was not answered")
  canonical <- either die pure =<< eitherDecodeFileStrict (run options)
  scenario <- either die pure (c1BodyRunDocument header exported canonical)
  createDirectory directory
  let runPath = directory </> "run.json"
  encodeFile runPath (scenario :: Value)
  digests <- traverse (\(role, path) -> (\digest -> object ["role" .= (role :: String), "path" .= path, "sha256" .= digest]) <$> sha256 path)
    [("canonical run document", run options), ("scenario run document", runPath), ("backup export", backupPath)
    , ("settings NAND", nandPath), ("SD card", cardPath)]
  let element (Element name value provenance) = object
        ([ "element" .= name, "value" .= value ] ++ case provenance of
          BodyRead record -> ["source" .= ("body-B read" :: String), "evidence" .= record]
          EmulatorDerived how -> ["source" .= ("emulator-derived" :: String), "evidence" .= how]
          Assumption why -> ["source" .= ("assumption" :: String), "evidence" .= why]
          Identity input -> ["source" .= ("identity" :: String), "evidence" .= input])
  BL.writeFile (directory </> "scenario.json") (encode (object
    [ "schema" .= (1 :: Int)
    , "scenario" .= ("c1-body-b" :: String)
    , "header" .= show header
    , "elements" .= map element (scenarioElements header cardElement exported)
    , "inputs" .= digests
    ]) <> "\n")
  putStrLn ("c1-body-scenario: " ++ runPath)
