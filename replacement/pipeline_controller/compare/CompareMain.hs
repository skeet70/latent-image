{-# LANGUAGE OverloadedStrings #-}

-- | pipeline-controller-compare RUNNER STOCK_FFBOOT PROBE_ELF FAULTS OUTPUT
--
-- Both sides run natively. Each of the FAULTS runs has one changed word in the owned code, chosen among those that took
-- effect in the clean run; the report lists the faults that showed neither a difference nor a stop.
module Main (main) where

import qualified ArmElf as E
import Control.Monad (forM, forM_, unless)
import Data.Aeson (eitherDecodeFileStrict, encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified Data.Set as S
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Probe
import Replacement.FileService.Native
import System.Directory (createDirectoryIfMissing, doesPathExist, removeDirectoryRecursive)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>))

stateBase :: Word32
stateBase = 0xc40000

stockCode :: [(String, Extent)]
stockCode =
  [ ("mode-rows", Extent 0xed7d64 0xed8048), ("numbers", Extent 0xee97f0 0xee9ff8), ("mode-cells", Extent 0xef4f00 0xef7900)
  , ("divide", Extent 0x89aa90 0x89cb00), ("word-divide", Extent 0x4d978 0x4da8c), ("copy", Extent 0x4357c 0x435ac) ]

data Row = Row {rowFunction, rowCompared, rowDifferent :: Word32, rowDetail :: [Word32]}

data Outcome = Compared Row | Stopped String

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  [runner, bootPath, probePath, faultText, output] -> do
    exists <- doesPathExist output
    unless (not exists) (fail "output exists")
    createDirectoryIfMissing True output
    boot <- B.readFile bootPath
    probeBytes <- B.readFile probePath
    probe <- either fail pure (E.parseElf probeBytes)
    entry <- symbol probe "xm1_compare"
    reportAt <- symbol probe "XM1_REPORT"
    stateEnd <- symbol probe "probe_state_end"
    let image = B.take 0xf00000 (B.drop (fromIntegral base) boot)
        code elf = Code
          { codeImageBase = base
          , codeExtents = [("probe", probeExtent elf)]
          , codeStockFunctions = []
          , codeRetained = stockCode
          , codeRetainedFunctions = [(low, high - low) | (_, Extent low high) <- stockCode] }
        zeros = B.replicate (fromIntegral (stateEnd - stateBase)) 0
        scenario row = Scenario ("row-" ++ show row) entry [DataRegion "report" stateBase zeros zeros] [Call entry [row] [] True] [] [] Nothing
        outcome observed
          | observationRunnerStatus observed /= "returned" = Stopped (observationRunnerStatus observed)
          | otherwise = case wordsOf (B.drop (fromIntegral (reportAt - stateBase)) (memory stateBase observed)) of
              function : compared : different : detail -> Compared (Row function compared different (take 10 detail))
              _ -> Stopped "short report"
        run label elf rows = do
          createDirectoryIfMissing True (output </> label)
          observed <- runRoleWithin (Limits 4000000 10000) runner (output </> label) (code elf) image (Owned "owned" elf) (map scenario rows)
          unless (all (not . null . observationRunnerStatus) observed) (fail (label ++ ": the runner refused a case, see its report"))
          pure (map outcome observed)
        cohort = [0 .. 46] :: [Word32]
    results <- run "compare" probe cohort
    good <- forM (zip cohort results) $ \(row, result) -> case result of
      Stopped status -> False <$ putStrLn ("STOPPED row " ++ show row ++ " " ++ status)
      Compared r -> do
        let equal = rowDifferent r == 0 && rowCompared r >= 36
        putStrLn ((if equal then "equal " else "DIFFERENT ") ++ hex (rowFunction r) ++ " " ++ show (rowCompared r) ++ " inputs" ++ (if equal then "" else ", " ++ show (rowDifferent r) ++ " differ, first " ++ unwords (map hex (rowDetail r))))
        pure equal
    used <- forM cohort $ \row -> eitherDecodeFileStrict (output </> "compare" </> "owned" </> ("row-" ++ show row ++ "-owned.report.json")) >>= either fail pure >>= either fail pure . effective
    let places = filter ((`S.member` S.fromList (concat used)) . fst) (ownedWords probe)
        wanted = read faultText :: Int
        chosen = [places !! (index * length places `div` wanted) | and good, index <- [0 .. wanted - 1], not (null places)]
    faults <- forM chosen $ \(at, offset) -> do
      elf <- either fail pure (E.parseElf (faulted offset probeBytes))
      seen <- run "fault" elf cohort <* removeDirectoryRecursive (output </> "fault")
      let noticed = or [case result of Stopped _ -> True; Compared r -> rowDifferent r > 0 | result <- seen]
      unless noticed (putStrLn ("UNNOTICED fault at " ++ hex at))
      pure (at, noticed)
    let passed = and good && length faults == wanted
        compared = sum [toInteger (rowCompared r) | Compared r <- results]
        document = object
          [ "suite" .= ("pipeline-controller-compare" :: String), "passed" .= passed, "ffboot_sha256" .= sha256Hex (sha256 boot), "probe_sha256" .= sha256Hex (sha256 probeBytes)
          , "functions" .= length results, "equal" .= length (filter id good), "inputs" .= compared, "effective_words" .= length places
          , "faults" .= length faults, "unnoticed" .= [hex at | (at, False) <- faults] ]
    putStrLn (show (length (filter id good)) ++ " of " ++ show (length good) ++ " functions equal over " ++ show compared ++ " inputs; " ++ show (length (filter snd faults)) ++ " of " ++ show (length faults) ++ " faults noticed")
    BL.writeFile (output </> "report.json") (encode document)
    lookupEnv "XM1_RUN_RESULT" >>= mapM_ (\directory -> BL.writeFile (directory </> "compare.json") (encode document))
    forM_ [() | not passed] (const exitFailure)
  _ -> fail "usage: pipeline-controller-compare RUNNER STOCK_FFBOOT PROBE_ELF FAULTS OUTPUT"
