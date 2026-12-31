{-# LANGUAGE OverloadedStrings #-}

-- | card-reader-suite RUNNER IMAGE4 CARDS PROBE_ELF OUTPUT CONTROL=ELF ...
--
-- CARDS is what `card-fixtures` wrote. Every card is mounted, searched and read by stock's bytes and by the owned reader,
-- and damaged ones are mounted. A check passes when each role gives its expected outcome; where the two differ by design,
-- the report says why. Every control must fail a check.
module Main (main) where

import qualified ArmElf as E
import Cases
import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Replacement.FileService.Native
import System.Directory (createDirectoryIfMissing, doesPathExist)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>))

image4Digest :: String
image4Digest = "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16"

data Probe = Probe {probeName :: String, probeElf :: E.Elf, probeDigest :: String, probeEntries :: (Word32, Word32)}

loadProbe :: String -> FilePath -> IO Probe
loadProbe name path = do
  bytes <- B.readFile path
  elf <- either fail pure (E.parseElf bytes)
  let entry symbol = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == symbol] of
        [at] -> pure (fromIntegral at)
        _ -> fail (path ++ ": no single " ++ symbol)
  Probe name elf (sha256Hex (sha256 bytes)) <$> ((,) <$> entry "card_reader_probe_mount" <*> entry "card_reader_probe_file")

data Row = Row {rowName :: String, rowCheck :: Check, rowStock, rowOwned :: Outcome, rowRuns :: [Observation]}

passed :: Row -> Bool
passed row = (rowStock row, rowOwned row) == checkExpected (rowCheck row)

rowReport :: Row -> Value
rowReport row = object
  [ "case" .= rowName row, "passed" .= passed row, "stock" .= short (rowStock row), "owned" .= short (rowOwned row)
  , "expected" .= (let (stock, owned) = checkExpected (rowCheck row) in [short stock, short owned]), "differs_because" .= checkReason (rowCheck row)
  , "instructions" .= map observationInstructions (rowRuns row) ]

-- | An outcome with a file's data as its digest.
short :: Outcome -> String
short outcome = case break (== '=') (reverse (show outcome)) of
  (digits, '=' : 'a' : 't' : 'a' : 'd' : rest) -> reverse rest ++ "data=" ++ show (length digits `div` 2) ++ ":" ++ take 16 (sha256Hex (sha256 (B.pack (map (fromIntegral . fromEnum) digits))))
  _ -> show outcome

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  runner : imagePath : cardsPath : probePath : output : controlArguments@(_ : _) -> do
    exists <- doesPathExist output
    unless (not exists) (fail "output exists")
    image4 <- B.readFile imagePath
    unless (sha256Hex (sha256 image4) == image4Digest) (fail "image 4 identity differs")
    cards <- readFile (cardsPath </> "cards.tsv") >>= either fail pure . parseCards
    owned <- loadProbe "owned" probePath
    controls <- forM controlArguments $ \argument -> case break (== '=') argument of
      (name, '=' : path) -> loadProbe name path
      _ -> fail ("control argument is not NAME=ELF: " ++ argument)
    batches <- fmap concat $ forM cards $ \card -> do
      bytes <- B.readFile (cardsPath </> (cardName card ++ ".img"))
      contents <- M.fromList <$> forM (cardFiles card) (\file -> (,) (fileIndex file) <$> B.readFile (cardsPath </> (cardName card ++ "-" ++ show (fileIndex file) ++ ".data")))
      pure ((cardName card, card, bytes, checks card contents, True)
        : [(cardName card ++ "-small", small, bytes, list, False) | (small, list) <- smallCard card]
        ++ [(cardName card ++ "-" ++ show damage, card, damageCard card damage bytes, refusals card, False) | damage <- [minBound .. maxBound]])
    let run name card bytes list role = do
          let directory = output </> name
          createDirectoryIfMissing True directory
          runRole runner directory (cardCode card bytes) (cardImage card image4 bytes) role list
        ownedRun name card bytes list probe = run name card bytes [ordinal index (checkOwned check (probeEntries probe)) | (index, check) <- zip [0 ..] list] (Owned (probeName probe) (probeElf probe))
    rows <- fmap concat $ forM batches $ \(name, card, bytes, list, _) -> do
      stocks <- run name card bytes [ordinal index (checkStock check) | (index, check) <- zip [0 ..] list] Stock
      owneds <- ownedRun name card bytes list owned
      pure [Row (name ++ ": " ++ checkName check) check (checkStockOutcome check stock) (checkOwnedOutcome check mine) [stock, mine] | (check, stock, mine) <- zip3 list stocks owneds]
    caught <- forM controls $ \control -> do
      failures <- fmap concat $ forM [batch | batch@(_, _, _, _, True) <- batches] $ \(name, card, bytes, list, _) -> do
        observed <- ownedRun name card bytes list control
        pure [name ++ ": " ++ checkName check | (check, observation) <- zip list observed, checkOwnedOutcome check observation /= snd (checkExpected check)]
      pure (control, failures)
    let failed = filter (not . passed) rows
        missed = [probeName control | (control, []) <- caught]
        verdict = null failed && null missed
        report = object
          [ "suite" .= ("card-reader" :: String), "image4_sha256" .= image4Digest, "owned_sha256" .= probeDigest owned
          , "decomp_commit" .= ("55436fc85c0560dd252b0410af6f2427fe198cd3" :: String), "passed" .= verdict, "cases" .= map rowReport rows
          , "controls" .= [object ["name" .= probeName control, "sha256" .= probeDigest control, "failed_checks" .= failures] | (control, failures) <- caught] ]
    BL.writeFile (output </> "report.json") (encode report)
    lookupEnv "XM1_RUN_RESULT" >>= mapM_ (\directory -> BL.writeFile (directory </> "card-reader.json") (encode report))
    forM_ failed $ \row -> putStrLn (rowName row ++ "\n  stock " ++ short (rowStock row) ++ "\n  owned " ++ short (rowOwned row) ++ "\n  expected " ++ (\(a, b) -> short a ++ " | " ++ short b) (checkExpected (rowCheck row)))
    putStrLn (show (length rows) ++ " checks, " ++ show (length failed) ++ " failed, " ++ show (length [() | row <- rows, Just _ <- [checkReason (rowCheck row)]])
      ++ " differ by design; " ++ show (length caught - length missed) ++ "/" ++ show (length caught) ++ " controls caught")
    unless verdict exitFailure
  _ -> fail "usage: card-reader-suite RUNNER IMAGE4 CARDS PROBE_ELF OUTPUT CONTROL=ELF ..."
  where
    -- Case ids take no path characters.
    ordinal :: Int -> Scenario -> Scenario
    ordinal index scenario = scenario {scenarioName = "case-" ++ show index}
