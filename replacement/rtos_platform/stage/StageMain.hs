{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Control.Monad (forM, forM_)
import Data.Aeson (FromJSON (..), Value, object, withObject, (.:), (.=))
import qualified Data.Aeson as J
import Data.Aeson.Types (Parser)
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified FujiAF.Host as H
import Numeric (readHex)
import Replacement.RtosOwnFirst.Regions (Domain (..), Extent (..), GuestAddress (..), domains, domainLabel, domainLoaderBase, extentBytes, extentEnd, extentStart, hexText)
import Replacement.RtosPlatform.Artifact
import Replacement.RtosPlatform.Bank (Bank (..), parseBank)
import Replacement.RtosPlatform.Retained
import Replacement.RtosPlatform.Union
import System.Directory (createDirectory, doesPathExist)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath ((</>))

newtype PlacementRow = PlacementRow (Word32, Int)
instance FromJSON PlacementRow where
  parseJSON = withObject "placement" $ \o -> do
    address <- o .: "address" :: Parser String
    bytes <- o .: "bytes"
    case address of
      '0' : 'x' : digits -> case readHex digits of
        [(value, "")] | value <= toInteger (maxBound :: Word32) -> pure (PlacementRow (fromInteger value, bytes))
        _ -> fail "bad placement address"
      _ -> fail "bad placement address"

newtype PlacementFile = PlacementFile [PlacementRow]
instance FromJSON PlacementFile where
  parseJSON = withObject "placement file" $ \o -> PlacementFile <$> o .: "placements"

placementSpans :: B.ByteString -> Either String [(Word32, Int)]
placementSpans bytes = case J.eitherDecodeStrict bytes of
  Left err -> Left err
  Right (PlacementFile rows) -> Right [span_ | PlacementRow span_ <- rows]

readInput :: FilePath -> IO B.ByteString
readInput path = H.readRegularWith (pure ()) False 0x10000000 path

fitValue :: Union -> Value
fitValue union = object
  [ "domains" .=
      [ object
          [ "domain" .= domainLabel domain
          , "runs" .= map extentValue (runs (domainMap union domain))
          , "total_run_bytes" .= totalRunBytes (domainMap union domain)
          , "total_demand_bytes" .= totalDemandBytes (domainMap union domain)
          , "result" .= resultValue (fit (domainMap union domain))
          ]
      | domain <- domains
      ]
  ]
  where
    extentValue extent = object ["start" .= addressText (extentStart extent), "end" .= addressText (extentEnd extent), "bytes" .= extentBytes extent]
    addressText (GuestAddress value) = hexText value
    resultValue (Right ()) = object ["status" .= ("fits" :: String)]
    resultValue (Left (CarrierDeficit domain group symbol bytes largest)) =
      object ["status" .= ("deficit" :: String), "domain" .= domainLabel domain, "group" .= groupLabel group, "symbol" .= symbol, "bytes" .= bytes, "largest_run" .= largest]
    resultValue (Left (TotalDeficit domain demand supply)) =
      object ["status" .= ("total-deficit" :: String), "domain" .= domainLabel domain, "demand" .= demand, "supply" .= supply]

main :: IO ()
main = do
  args <- getArgs
  case args of
    ["fit", carriersPath] -> do
      union <- either (H.failH . show) pure . parseUnion =<< readInput carriersPath
      let results = [fit (domainMap union domain) | domain <- domains]
      L.putStr (J.encode (fitValue union) <> L.singleton 10)
      if any isLeft results then exitFailure else pure ()
    ["root-stock", stockDat, stockA, stockB, rootDat, rootA, rootB] -> do
      stock <- either (H.failH . show) pure =<< (canonicalSource <$> readInput stockDat <*> readInput stockA <*> readInput stockB)
      root <- either (H.failH . show) pure =<< (canonicalSource <$> readInput rootDat <*> readInput rootA <*> readInput rootB)
      runsByDomain <- either (H.failH . show) pure (rootStockRuns stock root)
      let RootStockSource dat loaderA loaderB = rootStockSource
          runValue (Extent (GuestAddress lo) (GuestAddress hi)) = object ["start" .= hexText lo, "end" .= hexText hi]
      L.putStr (J.encode (object
        [ "root_stock_source" .= object ["dat_sha256" .= dat, "loader_a_sha256" .= loaderA, "loader_b_sha256" .= loaderB]
        , "a" .= map runValue (runsByDomain M.! DomainA)
        , "b" .= map runValue (runsByDomain M.! DomainB)
        ]) <> L.singleton 10)
    "retained-references" : inputs@[_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _] -> do
      (union, linked, source, stockImages, bank, bankBody) <- readStage inputs
      admitted <- either (H.failH . show) pure (admitLinked union source linked)
      let scope = admittedScope admitted
          images = [(domainLoaderBase domain, sourceLoaders source M.! domain) | domain <- domains]
            ++ stockImages ++ [(GuestAddress (bankStart bank), bankBody)]
      L.putStr (J.encode [referenceValue hit | (base, bytes) <- images, hit <- retainedUses scope union base bytes] <> L.singleton 10)
    ["owned-references", carriersPath, elfA, elfB] -> do
      union <- either (H.failH . show) pure . parseUnion =<< readInput carriersPath
      hits <- forM (zip domains [elfA, elfB]) $ \(domain, path) -> do
        owned <- readOwned path
        pure [(domain, use) | use <- prunedOwnedReferences (mapPrunedEntries (domainMap union domain)) owned]
      L.putStr (J.encode (map referenceValue (concat hits)) <> L.singleton 10)
    "stage" : inputs@[_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, output] -> do
      (union, linked, source, stockImages, bank, bankBody) <- readStage (init inputs)
      admitted <- either (H.failH . show) pure (admit union source linked)
      forM_ (stockImages ++ [(GuestAddress (bankStart bank), bankBody)]) $ \(base, bytes) ->
        either (H.failH . show) pure (admitRetained (admittedScope admitted) union base bytes)
      staged <- either (H.failH . show) pure (stage admitted)
      exists <- doesPathExist output
      H.ensure (not exists) (output ++ " already exists")
      createDirectory output
      B.writeFile (output </> "candidate.DAT") (stagedDat staged)
      forM_ domains $ \domain -> B.writeFile (output </> ("loader-" ++ domainLabel domain ++ ".bin")) (stagedLoader staged domain)
      L.writeFile (output </> "contract.json") (J.encode (contractValue staged) <> L.singleton 10)
      L.writeFile (output </> "bank-entries.json") (J.encode (map bankEntryValue (stagedBankEntries staged)) <> L.singleton 10)
      L.writeFile (output </> "protected-fetch-words.json") (J.encode
        [address | domain <- domains, GuestAddress address <- mapStockWords (domainMap union domain)] <> L.singleton 10)
    _ -> H.failH "usage: stage-platform fit CARRIERS | root-stock STOCK_DAT STOCK_LOADER_A STOCK_LOADER_B ROOT_DAT ROOT_LOADER_A ROOT_LOADER_B | owned-references CARRIERS ELF_A ELF_B | retained-references STAGE_INPUTS | stage STAGE_INPUTS NEW_OUTPUT_DIRECTORY, where STAGE_INPUTS = CARRIERS BIN_A ELF_A SYMBOLS_A DISASM_A PLACEMENT_A BIN_B ELF_B SYMBOLS_B DISASM_B PLACEMENT_B BANK_SYMBOLS SOURCE_DAT LOADER_A LOADER_B STOCK_IMAGE4 STOCK_IMAGE5 STOCK_IMAGE6 BANK_BODY"
  where
    isLeft (Left _) = True
    isLeft _ = False
    readOwned path = either H.failH pure . parseOwnedLink =<< readInput path
    readStage inputs = case inputs of
      [carriersPath, binA, elfA, symA, disA, placeA, binB, elfB, symB, disB, placeB, bankSymbols, datPath, loaderAPath, loaderBPath, image4Path, image5Path, image6Path, bankBodyPath] -> do
        union <- either (H.failH . show) pure . parseUnion =<< readInput carriersPath
        ownedA <- readOwned elfA
        ownedB <- readOwned elfB
        either (H.failH . show) pure (admitOwnedLinks union ownedA ownedB)
        image4 <- readInput image4Path
        image5 <- readInput image5Path
        image6 <- readInput image6Path
        either (H.failH . show) pure (admitStockImages image4 image5 image6)
        bankSymbolsBytes <- readInput bankSymbols
        bank <- either (H.failH . show) pure (parseBank bankSymbolsBytes)
        bankBody <- readInput bankBodyPath
        H.ensure (B.length bankBody == fromIntegral (bankEnd bank - bankStart bank)) "fixed body differs from bank symbol bounds"
        source <- either (H.failH . show) pure =<< (canonicalSource <$> readInput datPath <*> readInput loaderAPath <*> readInput loaderBPath)
        spansA <- either H.failH pure . placementSpans =<< readInput placeA
        spansB <- either H.failH pure . placementSpans =<< readInput placeB
        linked <- Linked <$> readInput binA <*> readInput symA <*> readInput disA <*> pure spansA <*> pure ownedA
          <*> readInput binB <*> readInput symB <*> readInput disB <*> pure spansB <*> pure ownedB <*> pure bankSymbolsBytes
        pure (union, linked, source, [(GuestAddress 0x61c400, image4), (GuestAddress 0xbf1a00, image5), (GuestAddress 0x1100000, image6)], bank, bankBody)
      _ -> H.failH "stage inputs: wrong argument count"
    bankEntryValue (BankEntryRow (GuestAddress address) old new) = object ["address" .= address, "old" .= old, "new" .= new]
    referenceValue (domain, Reference (GuestAddress site) kind (Extent (GuestAddress start) (GuestAddress end))) =
      object ["domain" .= domainLabel domain, "site" .= hexText site, "kind" .= show kind, "start" .= hexText start, "end" .= hexText end]
