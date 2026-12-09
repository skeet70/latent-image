{-# LANGUAGE OverloadedStrings #-}
-- | Writes a run document with the declared strobe charge-done input (Emulation.StrobeCharge) and a record of it.
module Main (main) where

import Control.Monad (when)
import Data.Aeson (Value, eitherDecodeFileStrict, encode, encodeFile, object, (.=))
import qualified Data.ByteString.Lazy as BL
import Emulation.StrobeCharge
import System.Directory (createDirectory, doesPathExist)
import System.Environment (getArgs)
import System.Exit (die)
import System.FilePath ((</>))
import System.Process (readProcess)

usage :: String
usage = "usage: strobe-charge-scenario --run RUN_DOCUMENT --charge done|not-done --output NEW_DIRECTORY\n\
  \Writes NEW_DIRECTORY/run.json, RUN_DOCUMENT with serial_gpio port 7 bit 2 (stock's strobe charge-done input,\n\
  \0xfff891d4) at the declared level, and NEW_DIRECTORY/scenario.json recording it. Host-only."

parse :: (Maybe FilePath, Maybe StrobeCharge, Maybe FilePath) -> [String] -> Either String (FilePath, StrobeCharge, FilePath)
parse (Just run, Just charge, Just output) [] = Right (run, charge, output)
parse (_, charge, output) ("--run" : value : rest) = parse (Just value, charge, output) rest
parse (run, _, output) ("--charge" : "done" : rest) = parse (run, Just ChargeDone, output) rest
parse (run, _, output) ("--charge" : "not-done" : rest) = parse (run, Just ChargeNotDone, output) rest
parse (run, charge, _) ("--output" : value : rest) = parse (run, charge, Just value) rest
parse _ _ = Left usage

sha256 :: FilePath -> IO String
sha256 path = take 64 <$> readProcess "sha256sum" ["--", path] ""

main :: IO ()
main = do
  (runPath, charge, directory) <- either die pure . parse (Nothing, Nothing, Nothing) =<< getArgs
  exists <- doesPathExist directory
  when exists (die (directory ++ " exists"))
  source <- either die pure =<< eitherDecodeFileStrict runPath
  scenario <- either die pure (strobeChargeInput charge source)
  createDirectory directory
  let out = directory </> "run.json"
  encodeFile out (scenario :: Value)
  digests <- traverse (\(role, path) -> (\digest -> object ["role" .= (role :: String), "path" .= path, "sha256" .= digest]) <$> sha256 path)
    [("source run document", runPath), ("scenario run document", out)]
  BL.writeFile (directory </> "scenario.json") (encode (object
    [ "schema" .= (1 :: Int)
    , "scenario" .= strobeChargeName charge
    , "input" .= object ["node" .= ("serial_gpio" :: String), "port" .= strobeChargePort, "bit" .= strobeChargeBit
                        , "level" .= (charge == ChargeNotDone), "address" .= ("0xfff891d4" :: String)]
    , "inputs" .= digests
    ]) <> "\n")
  putStrLn ("strobe-charge-scenario: " ++ out)
