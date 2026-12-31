{-# LANGUAGE OverloadedStrings #-}

-- | picture-order-suite RUNNER IMAGE4 IMAGE5 OWNED_ELF OUTPUT CONTROL_ELF
module Main (main) where

import qualified ArmElf as E
import Control.Monad (unless)
import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Emulation.Sha256 (sha256, sha256Hex)
import Data.Either (partitionEithers)
import PictureOrderCases (code, failureScenarios, ownedScenario, scenarios, stockScenario)
import Replacement.FileService.Native
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath ((</>))

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    [runner, image4Path, image5Path, ownedPath, output, controlPath] -> do
      createDirectoryIfMissing True output
      image4 <- B.readFile image4Path
      image5 <- B.readFile image5Path
      unless (map digest [image4, image5] == ["f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16", "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a"]) (fail "an image is not X-M1 1.50's")
      let image = image4 <> B.replicate (0x5d5600 - B.length image4) 0 <> image5
          cases = scenarios image
          (endless, failures) = partitionEithers (failureScenarios image)
          elf path = B.readFile path >>= either fail pure . E.parseElf
      owned <- elf ownedPath
      control <- elf controlPath
      stocks <- runRole runner output code image Stock (map stockScenario cases)
      owneds <- runRole runner output code image (Owned "owned" owned) (map ownedScenario cases)
      controls <- runRole runner output code image (Owned "control" control) (map ownedScenario cases)
      afterFailures <- runRole runner output code image (Owned "after-failure" owned) failures
      let compared = [(scenarioName current, compareRoles current stock mine) | ((current, _), stock, mine) <- zip3 cases stocks owneds]
          different = filter (not . null . snd) compared
          detected = fst (controlDetections controls)
          wrong = [(observationCase observation, observationMismatches observation) | observation <- afterFailures, not (observationPassed observation)]
      BL.writeFile (output </> "report.json") (encode (object ["cases" .= [object ["case" .= name, "differences" .= differences] | (name, differences) <- compared], "control_detections" .= detected]))
      mapM_ (\(name, differences) -> putStrLn (name ++ ": " ++ unwords differences)) (take 10 different)
      putStrLn (show (length cases) ++ " cases, " ++ show (length different) ++ " different; the control is caught by " ++ show (length detected))
      mapM_ putStrLn (take 10 endless)
      mapM_ (\(name, mismatches) -> putStrLn (name ++ ": " ++ unwords (take 4 mismatches))) (take 10 wrong)
      putStrLn (show (length failures) ++ " cases after a failure, " ++ show (length wrong) ++ " wrong; " ++ show (length endless) ++ " pictures never end")
      unless (null different && not (null detected) && not (null failures) && null wrong && null endless) exitFailure
    _ -> fail "usage: picture-order-suite RUNNER IMAGE4 IMAGE5 OWNED_ELF OUTPUT CONTROL_ELF"
  where
    digest = sha256Hex . sha256
