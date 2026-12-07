{-# LANGUAGE OverloadedStrings #-}
-- | Every route in stock-heap-demand.json, from each source, fits under the fixed image: its owned peak (measured,
-- or a stock peak plus task 43's stack), the allocator's 0x20-byte guard and 'generalHeapMargin'. A source's
-- measured owned peaks hold only for the bank ELF whose digest it names.
module Main (main) where

import Control.Monad (unless, when)
import Data.Aeson (FromJSON (..), eitherDecodeStrict', withObject, (.:), (.:?))
import qualified Data.ByteString as B
import qualified Data.Text as T
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Emulation.Sha256 (sha256File, sha256Hex)
import Replacement.Saclac.Artifact (HeapPeak (..), generalHeapArenaBase, generalHeapMargin, generalHeapSlack, ownedPeakBreak)
import System.Environment (getArgs)
import System.Exit (exitFailure)

newtype Break = Break Word32

instance FromJSON Break where
  parseJSON value = do
    text <- parseJSON value
    case readHex (T.unpack (T.drop 2 text)) of
      [(word, "")] | "0x" `T.isPrefixOf` text, word <= toInteger (maxBound :: Word32) -> pure (Break (fromInteger word))
      _ -> fail ("not a 0x-prefixed break: " ++ T.unpack text)

data Route = Route { routeName :: String, routePeaks :: [HeapPeak] }

instance FromJSON Route where
  parseJSON = withObject "route" $ \o -> do
    Break stock <- o .: "stock_peak_break"
    owned <- o .:? "owned_peak_break"
    Route <$> o .: "route" <*> pure (StockPeak stock : [OwnedPeak peak | Just (Break peak) <- [owned]])

data Source = Source { sourceName :: String, sourceRoutes :: [Route], sourceOwnedElf :: Maybe String }

instance FromJSON Source where
  parseJSON = withObject "source" $ \o -> Source <$> o .: "source" <*> o .: "routes" <*> o .:? "owned_elf_sha256"

newtype Demand = Demand [Source]

instance FromJSON Demand where
  parseJSON = withObject "heap demand" $ \o -> do
    schema <- o .: "schema"
    unless (schema == (2 :: Int)) (fail "unsupported heap demand schema")
    Demand <$> o .: "sources"

main :: IO ()
main = do
  [path, elfPath] <- getArgs
  Demand sources <- either (\e -> putStrLn e >> exitFailure) pure . eitherDecodeStrict' =<< B.readFile path
  elf <- sha256Hex <$> sha256File elfPath
  let rows = [(sourceName source, routeName route, peak) | source <- sources, route <- sourceRoutes source, peak <- routePeaks route]
      below = [name | (_, name, StockPeak peak) <- rows, peak < generalHeapArenaBase]
      refused = [row | row@(_, _, peak) <- rows, generalHeapSlack peak < 0]
      tightest = minimum [generalHeapSlack peak | (_, _, peak) <- rows]
      stale = [ sourceName source | source <- sources, sourceOwnedElf source /= Just elf
              , not (null [() | route <- sourceRoutes source, OwnedPeak _ <- routePeaks route]) ]
  when (null rows) (putStrLn "no measured routes" >> exitFailure)
  unless (null stale) (putStrLn ("owned peaks measured on another bank ELF than " ++ elf ++ ": " ++ unwords stale) >> exitFailure)
  unless (null below) (putStrLn ("stock peak below the arena base: " ++ unwords below) >> exitFailure)
  mapM_ (\(source, name, peak) -> putStrLn ("general heap refuses " ++ source ++ " " ++ name ++ ": owned peak 0x"
    ++ showHex (ownedPeakBreak peak) "" ++ ", " ++ show (negate (generalHeapSlack peak)) ++ " bytes over")) refused
  unless (null refused) exitFailure
  putStrLn ("general heap admits " ++ show (length rows) ++ " measured peaks with the " ++ show generalHeapMargin
    ++ "-byte margin; least slack beyond it " ++ show tightest ++ " bytes")
