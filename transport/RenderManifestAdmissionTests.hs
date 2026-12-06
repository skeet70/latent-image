{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (forM_, unless)
import qualified Data.Aeson as J
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import FujiAF.JSON (encodeCanonical)
import FujiAF.RamPush (RamPushManifest(..), readRamPushManifest)
import FujiAF.SHA256 (sha256)
import RamPushLayout (BankVariant, modalRenderBankVariant, modalRenderFrameBankVariant, publicationCountFor)
import System.Environment (getArgs)
import System.FilePath ((</>), takeDirectory)

main :: IO ()
main = do
  arguments <- getArgs
  path <- case arguments of
    [manifest] -> pure manifest
    _ -> fail "usage: render-manifest-admission-tests RAM_PUSH_MANIFEST"
  manifest <- readRamPushManifest path
  variant <- maybe (fail "render manifest lacks a bank variant") pure (manifestBankVariant manifest)
  expectedSources <- maybe (fail "expected the render or render-frame manifest") pure (lookup variant renderSourceCounts)
  let publications = length (manifestPublications manifest)
  unless (publications == publicationCountFor variant)
    (fail ("render manifest has " ++ show publications ++ " publications, not " ++ show (publicationCountFor variant)))
  bytes <- B.readFile (takeDirectory path </> "render-source-identity.json")
  sources <- either fail pure (J.eitherDecodeStrict' bytes :: Either String (M.Map FilePath String))
  unless (M.size sources == expectedSources && encodeCanonical (J.toJSON sources) == bytes)
    (fail ("render source identity must contain " ++ show expectedSources ++ " canonical source hashes"))
  unless (lookup "render_sources_sha256" (sourceIdentity manifest) == Just (sha256 bytes))
    (fail "render source identity digest differs from manifest")
  forM_ (M.toList sources) $ \(source, expected) -> do
    actual <- sha256 <$> B.readFile source
    unless (actual == expected) (fail ("render source identity differs: " ++ source))
  putStrLn ("render manifest admitted: " ++ show publications ++ " publications, " ++ show (length (sourceIdentity manifest))
    ++ " source identities, " ++ show expectedSources ++ " render sources verified")

-- | The render sources host/firmware/BuildRecipeBank.hs binds for each render variant.
renderSourceCounts :: [(BankVariant, Int)]
renderSourceCounts = [(modalRenderBankVariant, 15), (modalRenderFrameBankVariant, 21)]
