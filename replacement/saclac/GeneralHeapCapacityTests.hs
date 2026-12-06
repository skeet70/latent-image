{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (unless, when)
import Data.Aeson (FromJSON (..), eitherDecodeStrict', withObject, (.:))
import qualified Data.ByteString as B
import qualified Data.Text as T
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.Saclac.Artifact (generalHeapAdmits, generalHeapArenaBase)
import System.Environment (getArgs)
import System.Exit (exitFailure)

data Demand = Demand { demandRoute :: String, demandPeak :: Word32 }

instance FromJSON Demand where
  parseJSON = withObject "route demand" $ \o -> do
    route <- o .: "route"
    text <- o .: "peak_break"
    case readHex (T.unpack (T.drop 2 text)) of
      [(value, "")] | "0x" `T.isPrefixOf` text, value <= toInteger (maxBound :: Word32) -> pure (Demand route (fromInteger value))
      _ -> fail ("peak_break is not 0x-prefixed hex: " ++ T.unpack text)

newtype Demands = Demands [Demand]

instance FromJSON Demands where
  parseJSON = withObject "stock heap demand" $ \o -> do
    schema <- o .: "schema"
    unless (schema == (1 :: Int)) (fail "unsupported stock heap demand schema")
    Demands <$> o .: "routes"

main :: IO ()
main = do
  [path] <- getArgs
  Demands demands <- either (\e -> putStrLn e >> exitFailure) pure . eitherDecodeStrict' =<< B.readFile path
  when (null demands) (putStrLn "no measured routes" >> exitFailure)
  let below = [demandRoute d | d <- demands, demandPeak d < generalHeapArenaBase]
      refused = [d | d <- demands, not (generalHeapAdmits (demandPeak d))]
  unless (null below) (putStrLn ("peak below the arena base: " ++ unwords below) >> exitFailure)
  mapM_ (\d -> putStrLn ("general heap refuses " ++ demandRoute d ++ ": stock peak break 0x" ++ showHex (demandPeak d) "")) refused
  unless (null refused) exitFailure
  putStrLn ("general heap admits " ++ show (length demands) ++ " measured stock routes")
