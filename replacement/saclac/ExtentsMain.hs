{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

-- | Emits the linker script and the census sites file from the declared
-- extents, so the two extents are typed once. The sites file's owned post,
-- owned callback and owned client call entries are bound from the linked image
-- variants it observes; owned callbacks come from the payload contract's
-- declared identities.
module Main (main) where

import qualified Data.Aeson as J
import qualified Data.Aeson.Types as J
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Word (Word32)
import FujiAF.Host (failH)
import Replacement.RtosPlatform.Aggregate (CarrierUnion, parseCarrierUnion)
import Replacement.Saclac.Artifact (Admitted, admit, bankStackEntries, task43StackAllowances)
import Replacement.Saclac.Placement (bindOwnedEntries, bindOwnedPosts, insertWatchRanges, renderAllowlist, renderLinkerScript, renderLinkerScriptDebug)
import System.Environment (getArgs)

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    ["linker-script", carriersPath] -> do
      union <- readCarriers carriersPath
      putStr (renderLinkerScript union)
    ["linker-script-debug", carriersPath] -> do
      union <- readCarriers carriersPath
      putStr (renderLinkerScriptDebug union)
    ["allowlist", carriersPath, outputPath] -> do
      union <- readCarriers carriersPath
      L.writeFile outputPath (J.encode (renderAllowlist union))
    "stack-entries" : carriersPath : image@[_, _, _, _, _] -> do
      union <- readCarriers carriersPath
      admitted <- admitImage union image
      manifest <- either (failH . show) pure (bankStackEntries union admitted)
      mapM_ (\(name, budget) -> putStrLn (name ++ " " ++ show budget)) manifest
    "task43-stack-allowances" : variant | variant `elem` [[], ["c1"]] -> do
      let (callback, kernel, interrupt) = task43StackAllowances (variant == ["c1"])
      L.putStr (J.encode (J.object ["callback_bytes" J..= callback, "kernel_bytes" J..= kernel, "interrupt_bytes" J..= interrupt]))
    "census-sites" : inputPath : fieldsPath : outputPath : carriersPath : images@(_ : _) | length images `mod` 5 == 0 -> do
      union <- readCarriers carriersPath
      value <- either failH pure . J.eitherDecode =<< L.readFile inputPath
      identities <- either failH pure . (J.parseEither declaredIdentities =<<) . J.eitherDecode =<< L.readFile fieldsPath
      admitted <- mapM (admitImage union) (groups images)
      updated <- either failH pure (insertWatchRanges value >>= bindOwnedPosts admitted >>= bindOwnedEntries identities admitted)
      L.writeFile outputPath (J.encode updated)
    _ -> failH "usage: saclac-extents linker-script CARRIERS | linker-script-debug CARRIERS | allowlist CARRIERS OUTPUT | stack-entries CARRIERS ELF BIN SYMBOLS DISASM SECTIONS | task43-stack-allowances [c1] | census-sites INPUT FIELDS OUTPUT CARRIERS (ELF BIN SYMBOLS DISASM SECTIONS)..."

readCarriers :: FilePath -> IO CarrierUnion
readCarriers path = either failH pure . parseCarrierUnion =<< B.readFile path

-- | Every declared identity's stock value and replacement symbol.
declaredIdentities :: J.Value -> J.Parser [(Word32, String)]
declaredIdentities = J.withObject "payload contract" $ \contract -> do
  messages <- contract J..: "messages" :: J.Parser [J.Value]
  concat <$> mapM fromMessage messages
  where
    fromMessage = J.withObject "message" $ \message -> do
      fields <- message J..:? "fields" J..!= []
      concat <$> mapM fromField fields
    fromField = J.withObject "field" $ \field -> do
      declared <- field J..:? "identity"
      case declared of
        Nothing -> pure []
        Just identity -> J.withObject "identity" (\row -> (\value symbol -> [(value, symbol)]) <$> row J..: "stock_value" <*> row J..: "replacement_symbol") identity

groups :: [a] -> [[a]]
groups [] = []
groups items = let (group, rest) = splitAt 5 items in group : groups rest

admitImage :: CarrierUnion -> [FilePath] -> IO Admitted
admitImage union paths = case paths of
  [elf, bin, symbols, disasm, sections] ->
    either (failH . show) pure =<<
      (admit union <$> B.readFile elf <*> B.readFile bin <*> B.readFile symbols <*> B.readFile disasm <*> B.readFile sections)
  _ -> failH "an image is ELF BIN SYMBOLS DISASM SECTIONS"
