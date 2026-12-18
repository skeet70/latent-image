{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (foldM)
import Data.Aeson (encode, object, (.=))
import Data.Bits ((.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy.Char8 as L
import Data.List (sortOn)
import Data.Word (Word32)
import qualified Emulation.Image4Staging as I
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified Replacement.FixedImage.Layout as Layout
import qualified Replacement.FixedImage.Record as R
import System.Directory (canonicalizePath)
import System.Environment (getArgs, getEnv)
import System.Exit (ExitCode (ExitSuccess))
import System.FilePath ((</>))

rootEntry :: Word32
rootEntry = 0x69d160

sha :: B.ByteString -> String
sha = SHA.sha256Hex . SHA.sha256

checked :: Either String a -> IO a
checked = either H.failH pure

run :: FilePath -> [String] -> IO ()
run tool arguments = do
  (stopped, status, _, errors) <- H.runBounded 120000000 1048576 tool arguments B.empty
  H.ensure (not stopped && status == ExitSuccess) (show errors)

rootPublication :: Word32 -> Word32 -> Either String R.Publication
rootPublication entry old =
  let delta = toInteger entry - toInteger rootEntry - 8
  in if delta `mod` 4 == 0 && delta >= 0 && delta < 0x2000000
    then R.publication rootEntry old (0xea000000 .|. fromInteger (delta `div` 4))
    else Left "Root telemetry bank entry is not an A32 branch target"

verifyChanges :: B.ByteString -> B.ByteString -> [(Word32, B.ByteString, B.ByteString)] -> IO ()
verifyChanges stock boot changes = do
  H.ensure (B.length stock == B.length boot) "FFBOOT extent changed"
  end <- foldM check 0 (sortOn (\(start, _, _) -> start) changes)
  H.ensure (B.drop end stock == B.drop end boot) "FFBOOT suffix changed"
  where
    check cursor (startWord, before, after) = do
      let start = fromIntegral startWord
          len = B.length before
          spanAt at count = B.take count . B.drop at
      H.ensure (start >= cursor && len == B.length after && start + len <= B.length boot
        && spanAt cursor (start - cursor) stock == spanAt cursor (start - cursor) boot
        && spanAt start len stock == before && spanAt start len boot == after) "FFBOOT change differs from its admitted extent"
      pure (start + len)

stage :: I.Tools -> FilePath -> FilePath -> FilePath -> FilePath -> FilePath -> IO ()
stage tools buildImage bodyPath symbolsPath datPath image4Path = do
  work <- getEnv "XM1_RUN_WORK" >>= canonicalizePath
  result <- getEnv "XM1_RUN_RESULT" >>= canonicalizePath
  scratch <- I.validateScratchDirectory work
  sourcePath <- canonicalizePath datPath
  decoder <- canonicalizePath (I.decoderPath tools)
  dat <- H.readRegular (64 * 1024 * 1024) sourcePath
  image4 <- H.readRegular 0x300000 image4Path
  H.ensure (sha image4 == "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16") "source image4 is not canonical"
  body <- H.readRegular (fromIntegral (Layout.imageLimit - Layout.imageBase - Layout.headerBytes)) bodyPath
  symbols <- H.readRegular 0x400000 symbolsPath >>= checked . F.parseSymbols
  let symbol name = checked (F.lookupSymbol symbols name)
      address name = F.symbolAddress <$> symbol name
  entry <- address "xm1_root_telemetry"
  first <- address "__fixed_body_start"
  end <- address "__fixed_body_end"
  bssFirst <- address "__fixed_bss_start"
  bssEnd <- address "__fixed_bss_end"
  trace <- symbol "XM1_TRACE"
  let traceBytes = F.symbolSize trace
  H.ensure (entry == first && F.symbolAddress trace == bssFirst && traceBytes == 0x6f00
    && bssFirst `mod` 32 == 0 && bssEnd == bssFirst + traceBytes) "linked trace storage leaves its zero extent"
  let stockRoot = U.word32At image4 (fromIntegral (rootEntry - 0x61c400))
  hook <- checked (rootPublication entry stockRoot)
  let rows = hook : R.reservationPublications
      build = R.crc32 (body <> B.concat [U.putWord32 new | R.Publication _ _ _ new <- rows])
  patched <- checked (R.applyPublications R.Image4 (R.LoadAddress 0x61c400) rows image4)
  bank <- checked (R.makeRecord (R.BuildId build) (R.BodyBounds first end) (R.Bss bssFirst bssEnd) body)
  staged <- I.candidateDat <$> I.runImage4Staging tools scratch dat dat patched
  parsed <- checked (U.parseContainer staged)
  candidate <- checked (R.stageRecord bank (U.parsedParts parsed) >>= U.rebuildContainer parsed)
  let input = work </> "candidate.DAT"
      stockDir = work </> "stock"
      output = work </> "root-telemetry-sd"
  B.writeFile input candidate
  run buildImage [decoder, "build", sourcePath, stockDir]
  run buildImage [decoder, "build", sourcePath, "--candidate", input, output]
  stock <- H.readRegular 0x2000000 (stockDir </> "ffboot.bin")
  boot <- H.readRegular 0x2000000 (output </> "ffboot.bin")
  ffsys <- H.readRegular 4096 (output </> "ffsys.bin")
  H.ensure (sha stock == "ebf77d9e0117237ff5406a26373103d0c41072c7a53816099e069b9b53de31f7"
    && sha ffsys == "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e") "stock envelope changed"
  verifyChanges stock boot ((Layout.imageBase, B.replicate (B.length bank) 0, bank) :
    [(at, U.putWord32 old, U.putWord32 new) | R.Publication _ at old new <- rows])
  let zeroTrace = B.take (fromIntegral traceBytes) (B.drop (fromIntegral bssFirst) boot)
  H.ensure (B.length zeroTrace == fromIntegral traceBytes && B.all (== 0) zeroTrace) "FFBOOT does not carry fresh zero trace storage"
  L.writeFile (result </> "root-telemetry-sd.json") (encode (object
    [ "card_use" .= ("emulator-only" :: String), "firmware_sha256" .= sha dat, "ffboot_sha256" .= sha boot, "ffsys_sha256" .= sha ffsys
    , "body_sha256" .= sha body, "entry" .= entry, "root_entry" .= rootEntry, "build_id" .= build
    , "bank_base" .= Layout.imageBase, "bank_bytes" .= B.length bank, "initial_trace_sha256" .= sha zeroTrace
    , "trace_address" .= bssFirst, "trace_bytes" .= traceBytes, "publication_words" .= length rows
    ]) <> "\n")

main :: IO ()
main = getArgs >>= \args -> case args of
  [encoder, rebuild, decoder, builder, body, symbols, dat, image4] ->
    stage (I.Tools encoder rebuild decoder) builder body symbols dat image4
  _ -> H.failH "usage: stage-root-telemetry ENCODER REBUILD DECODER BUILD_SD BODY SYMBOLS CANONICAL_DAT CANONICAL_IMAGE4"
