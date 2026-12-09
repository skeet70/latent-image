{-# LANGUAGE OverloadedStrings #-}

-- | guard-check FFLZD DAT SYMBOLS STOCK_IMAGE4 (lock|issuers) OUT_JSON
--
-- Decodes the staged DAT's image 4 and reports every persistence guard row of
-- `Replacement.Saclac.Artifact` (`issuerGuards`, `lockGuards`): the stock entry, its stock word, the
-- linked refuser, the A32 `b` the stager publishes and the word the DAT holds. `lock` requires
-- every row published; `issuers` (the issuer-only control) requires the issuer rows published and
-- every other row at its stock word. Exits 1 when a requirement fails.
module Main (main) where

import Data.Aeson (object, (.=))
import qualified Data.Aeson as Aeson
import Data.Bits (complement, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as BL
import Data.Word (Word32)
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import Numeric (showHex)
import Replacement.Saclac.Artifact (issuerGuards, lockGuards)
import System.Directory (getTemporaryDirectory)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)

image4Base :: Word32
image4Base = 0x61c400

main :: IO ()
main = do
  arguments <- getArgs
  (decoder, datPath, symbolsPath, stockPath, mode, output) <- case arguments of
    [decoder, datPath, symbolsPath, stockPath, mode, output] | mode `elem` ["lock", "issuers"] ->
      pure (decoder, datPath, symbolsPath, stockPath, mode, output)
    _ -> H.failH "usage: guard-check FFLZD DAT SYMBOLS STOCK_IMAGE4 (lock|issuers) OUT_JSON"
  symbols <- H.readRegular (64 * 1024 * 1024) symbolsPath >>= either H.failH pure . F.parseSymbols
  stock <- H.readRegular (16 * 1024 * 1024) stockPath
  staged <- decodeImage4 decoder datPath
  rows <- mapM (row symbols stock staged mode) ([(a, n, True) | (a, n) <- issuerGuards] ++ [(a, n, mode == "lock") | (a, n) <- lockGuards])
  let failed = [name | (name, ok, _) <- rows, not ok]
  BL.writeFile output (Aeson.encode (object
    [ "dat" .= datPath, "mode" .= mode, "failed" .= not (null failed), "guards" .= [value | (_, _, value) <- rows] ]))
  mapM_ (\(name, ok, _) -> putStrLn ((if ok then "ok " else "FAILED ") ++ name)) rows
  if null failed then pure () else hPutStrLn stderr ("guard-check: " ++ unwords failed) >> exitFailure
 where
  row symbols stock staged mode (address, name, required) = do
    let offset = fromIntegral (address - image4Base)
        original = U.word32At stock offset
        held = U.word32At staged offset
        linked = either (const Nothing) (Just . F.symbolAddress) (F.lookupSymbol symbols name)
        branch = fmap (branchTo address) linked
        published = Just held == branch
        ok | required = published
           | mode == "issuers" = held == original
           | otherwise = published
    pure (name, ok, object
      [ "entry" .= hex address, "refuser" .= name, "refuser_address" .= fmap hex linked
      , "original_word" .= hex original, "publication_word" .= fmap hex branch, "staged_word" .= hex held
      , "required" .= required, "published" .= published, "ok" .= ok ])

-- | The A32 `b` from `address` to `target`.
branchTo :: Word32 -> Word32 -> Word32
branchTo address target = 0xea000000 .|. (fromInteger ((toInteger target - toInteger address - 8) `div` 4) .&. 0xffffff)

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

decodeImage4 :: FilePath -> FilePath -> IO B.ByteString
decodeImage4 decoder datPath = do
  dat <- H.readRegular (64 * 1024 * 1024) datPath
  parts <- either H.failH (pure . U.parsedParts) (U.parseContainer dat)
  let record = U.partRecord4 parts
  temporary <- getTemporaryDirectory
  H.withTemporaryAt temporary "guard-check-" $ \directory -> do
    let stream = directory </> "record4.bin"
        decoded = directory </> "image4.bin"
    B.writeFile stream (B.map complement (U.serializeRecord record))
    (timed, status, out, err) <- H.runBounded 600000000 1048576 decoder
      [stream, "0", decoded, show (U.recDecodedSize (U.recHeader record))] B.empty
    H.ensure (not timed && status == ExitSuccess) ("image 4 decode failed: " ++ C.unpack (out <> err))
    H.readRegular (16 * 1024 * 1024) decoded
