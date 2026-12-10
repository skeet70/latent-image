{-# LANGUAGE OverloadedStrings #-}
-- | Writes C1's declared body-state scenario: the run document carrying the stock-made backup state with lens detect
-- deasserted and the SD host declaring the scenario's card, and a manifest naming every element, its value, its source
-- and the digests of the inputs a route boots with it. Also derives a run document from one a session booted with:
-- the companion carried from that session's backup export, or the SD host declaring another card.
module Main (main) where

import Control.Monad (unless, when)
import Data.Aeson (Value (..), eitherDecodeFileStrict, encode, encodeFile, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Maybe (fromMaybe)
import Data.Word (Word8)
import Numeric (readHex)
import Emulation.BodyScenario
import FujiModPaths (fujimodRun)
import System.Directory (createDirectory, doesPathExist)
import System.Environment (getArgs)
import System.Exit (die)
import System.FilePath ((</>))
import System.IO (IOMode (ReadMode), hFileSize, withBinaryFile)
import System.Process (readProcess)

usage :: String
usage = "usage: c1-body-scenario --backup BACKUP.json --nand NAND --card CARD --output NEW_DIRECTORY [--run RUN_DOCUMENT]\n\
  \         [--session-card] [--control-header]\n\
  \       c1-body-scenario --run RUN_DOCUMENT --output NEW_DIRECTORY [--carry BACKUP.json [--boot-status 0xNN]] [--card CARD]\n\
  \BACKUP and NAND are the RAM-push bridge's backup-export and nand-export after stock's first start (the scenario's\n\
  \make run); CARD is the SD card image, the camera session's own image with --session-card. Writes run.json\n\
  \(RUN_DOCUMENT, default the canonical FujiMod X-M1 one, with body B's backup header, or the make run's with\n\
  \--control-header, the rest of the backup state, lens detect deasserted and the SD host declaring CARD's capacity)\n\
  \and scenario.json. Boot routes with run.json as the run document, NAND as --committed-nand with\n\
  \--programmed-settings, and CARD as --sd-card-image.\n\
  \Without --backup it writes run.json from RUN_DOCUMENT, the document a session booted with: with --carry, the\n\
  \companion as that session's backup-export left it (every register, boot status included, and the clock counter),\n\
  \and with --boot-status, for an export taken in the POWER OFF terminal, boot status 0x60 as given (the value the\n\
  \next switch-on boot reads; body B read 0x12 after an ordinary power-off); with --card, the SD host declaring CARD.\n\
  \derived.json lists those values and the inputs' digests. Host-only."

data Options = Options {output, backup, carry, nand, card, run :: Maybe FilePath, bootStatus :: Maybe Word8, sessionCard, control :: Bool}

parse :: Options -> [String] -> Either String Options
parse options [] = Right options
parse options ("--output" : value : rest) = parse options {output = Just value} rest
parse options ("--backup" : value : rest) = parse options {backup = Just value} rest
parse options ("--carry" : value : rest) = parse options {carry = Just value} rest
parse options ("--nand" : value : rest) = parse options {nand = Just value} rest
parse options ("--card" : value : rest) = parse options {card = Just value} rest
parse options ("--run" : value : rest) = parse options {run = Just value} rest
parse options ("--session-card" : rest) = parse options {sessionCard = True} rest
parse options ("--control-header" : rest) = parse options {control = True} rest
parse options ("--boot-status" : ('0' : 'x' : digits) : rest)
  | [(value, "")] <- readHex digits, value <= (0xff :: Integer) = parse options {bootStatus = Just (fromInteger value)} rest
parse _ _ = Left usage

sha256 :: FilePath -> IO String
sha256 path = take 64 <$> readProcess "sha256sum" ["--", path] ""

-- | The card image's sectors and how many of them hold a nonzero byte, read in 1 MiB chunks.
readCardGeometry :: FilePath -> IO CardGeometry
readCardGeometry path = withBinaryFile path ReadMode $ \handle -> do
  size <- hFileSize handle
  unless (size `mod` 512 == 0) (die (path ++ " is not whole 512-byte sectors"))
  let count total = do
        chunk <- B.hGet handle (2048 * 512)
        if B.null chunk
          then pure total
          else count (total + toInteger (length [() | at <- [0, 512 .. B.length chunk - 512], B.any (/= 0) (B.take 512 (B.drop at chunk))]))
  CardGeometry (size `div` 512) <$> count 0

main :: IO ()
main = do
  options <- either die pure . parse (Options Nothing Nothing Nothing Nothing Nothing Nothing Nothing False False) =<< getArgs
  let required field = maybe (die usage) pure (field options)
  directory <- required output
  exists <- doesPathExist directory
  when exists (die (directory ++ " exists"))
  case backup options of
    Just backupPath -> assemble options backupPath (fromMaybe fujimodRun (run options)) directory
    Nothing -> do
      session <- required run
      unless (carry options /= Nothing || bootStatus options == Nothing) (die usage)
      derive session (carry options) (bootStatus options) (card options) directory

-- | A run document derived from SESSION, and derived.json.
derive :: FilePath -> Maybe FilePath -> Maybe Word8 -> Maybe FilePath -> FilePath -> IO ()
derive session carried status cardPath directory = do
  exported <- traverse (\path -> either die pure . parseBackup =<< either die pure =<< eitherDecodeFileStrict path) carried
  geometry <- traverse readCardGeometry cardPath
  document <- either die pure =<< eitherDecodeFileStrict session
  let carryDocument = maybe carriedRunDocument carriedWithBootStatus status
  derived <- either die pure (maybe Right carryDocument exported document >>= maybe Right withCard geometry)
  createDirectory directory
  let runPath = directory </> "run.json"
  encodeFile runPath (derived :: Value)
  digests <- traverse (\(role, path) -> (\digest -> object ["role" .= (role :: String), "path" .= path, "sha256" .= digest]) <$> sha256 path)
    ([("session run document", session)] ++ [("backup export", path) | Just path <- [carried]]
      ++ [("SD card", path) | Just path <- [cardPath]] ++ [("derived run document", runPath)])
  BL.writeFile (directory </> "derived.json") (encode (object
    [ "schema" .= (1 :: Int)
    , "carried" .= fmap (\backup' -> object
        [ "header" .= backupHeader backup'
        , "header_valid" .= headerValid (backupHeader backup')
        , "date_set" .= dateSet (backupHeader backup')
        , "boot_status" .= maybe [value | (0x60, value) <- backupRegisters backup'] pure status
        , "exported_boot_status" .= [value | (0x60, value) <- backupRegisters backup']
        , "clock_seconds" .= backupSeconds backup' ]) exported
    , "card" .= fmap (\(CardGeometry sectors nonzero) -> object ["sectors" .= sectors, "nonzero_sectors" .= nonzero]) geometry
    , "inputs" .= digests
    ]) <> "\n")
  putStrLn ("c1-body-scenario: " ++ runPath)

assemble :: Options -> FilePath -> FilePath -> FilePath -> IO ()
assemble options backupPath canonicalPath directory = do
  let required field = maybe (die usage) pure (field options)
      header = if control options then StockMadeHeader else BodyBHeader
  nandPath <- required nand
  cardPath <- required card
  let cardElement
        | sessionCard options = (cardPath ++ " (SHA-256 under inputs)", Identity "the camera session's own SD image")
        | otherwise = (cardPath ++ " (SHA-256 under inputs)", Assumption "stands in for the camera session's SD image until that image is built")
  exported <- either die pure . parseBackup =<< either die pure =<< eitherDecodeFileStrict backupPath
  when (not (dateSet (backupHeader exported))) (die "the backup header's date-set flag is clear: stock's date screen was not answered")
  geometry <- readCardGeometry cardPath
  canonical <- either die pure =<< eitherDecodeFileStrict canonicalPath
  scenario <- either die pure (c1BodyRunDocument header exported canonical >>= withCard geometry)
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
          Assumption why -> ["source" .= ("assumption" :: String), "evidence" .= why]
          Identity input -> ["source" .= ("identity" :: String), "evidence" .= input])
  BL.writeFile (directory </> "scenario.json") (encode (object
    [ "schema" .= (1 :: Int)
    , "scenario" .= ("c1-body-b" :: String)
    , "header" .= show header
    , "card" .= object ["sectors" .= cardSectors geometry, "nonzero_sectors" .= cardNonzeroSectors geometry]
    , "elements" .= map element (scenarioElements header cardElement exported)
    , "inputs" .= digests
    ]) <> "\n")
  putStrLn ("c1-body-scenario: " ++ runPath)
