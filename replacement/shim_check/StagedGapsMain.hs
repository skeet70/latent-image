{-# LANGUAGE OverloadedStrings #-}
-- | staged-gaps FFLZD DAT ELF STOCK_IMAGE4 STOCK_IMAGE5 OUT_JSON
--
-- The gate's own extent against what the stager writes: every word inside one of the linked image's load segments
-- that the gate does not count as the image's own (`LinkedReferences.ownExtent`: a gap between its sections) and that
-- lies in image 4 or image 5 holds, in the staged DAT, the pinned stock word. Writes each differing word with the
-- counts of gap words checked per image and outside both; exits 1 when a word differs.
module Main (main) where

import qualified ArmElf as E
import Data.Aeson (object, (.=))
import qualified Data.Aeson as Aeson
import Data.Bits (complement)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as BL
import Data.Word (Word32)
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified LinkedReferences
import System.Directory (getTemporaryDirectory)
import System.Environment (getArgs)
import System.Exit (ExitCode (..), exitFailure)
import System.FilePath ((</>))

main :: IO ()
main = do
  arguments <- getArgs
  (decoder, datPath, elfPath, stock4Path, stock5Path, output) <- case arguments of
    [decoder, datPath, elfPath, stock4Path, stock5Path, output] -> pure (decoder, datPath, elfPath, stock4Path, stock5Path, output)
    _ -> H.failH "usage: staged-gaps FFLZD DAT ELF STOCK_IMAGE4 STOCK_IMAGE5 OUT_JSON"
  elf <- H.readRegular (256 * 1024 * 1024) elfPath >>= either H.failH pure . E.parseElf
  stock4 <- H.readRegular (16 * 1024 * 1024) stock4Path
  stock5 <- H.readRegular (16 * 1024 * 1024) stock5Path
  dat <- H.readRegular (64 * 1024 * 1024) datPath
  parts <- either H.failH (pure . U.parsedParts) (U.parseContainer dat)
  staged4 <- decode decoder (U.partRecord4 parts)
  staged5 <- decode decoder (U.partRecord5 parts)
  let images = [("image4" :: String, 0x61c400 :: Word32, stock4, staged4), ("image5", 0xbf1a00, stock5, staged5)]
      gaps =
        [ address
        | segment <- E.elfSegments elf, E.loadSegment segment
        , let low = E.segmentAddress segment
              high = toInteger low + toInteger (E.segmentMemorySize segment)
        , address <- takeWhile (\a -> toInteger a + 4 <= high) [(low + 3) `div` 4 * 4, (low + 3) `div` 4 * 4 + 4 ..]
        , not (LinkedReferences.ownExtent elf address)
        ]
      placed address = [(name, base, stock, staged) | (name, base, stock, staged) <- images, address >= base, toInteger address + 4 <= toInteger base + toInteger (B.length stock)]
      checked = [(address, name, U.word32At stock offset, U.word32At staged offset) | address <- gaps, (name, base, stock, staged) <- placed address, let offset = fromIntegral (address - base)]
      differing = [(address, name, old, new) | (address, name, old, new) <- checked, old /= new]
      count name = length [() | (_, image, _, _) <- checked, image == name]
  BL.writeFile output (Aeson.encode (object
    [ "dat" .= datPath, "elf" .= elfPath, "gap_words" .= length gaps
    , "image4_words" .= count "image4", "image5_words" .= count "image5", "outside_stock_images" .= (length gaps - length checked)
    , "differing" .= [object ["address" .= LinkedReferences.hex address, "image" .= name, "stock" .= LinkedReferences.hex old, "staged" .= LinkedReferences.hex new] | (address, name, old, new) <- differing] ]))
  putStrLn ("gap words " ++ show (length gaps) ++ ": image 4 " ++ show (count "image4") ++ ", image 5 " ++ show (count "image5")
    ++ ", outside both " ++ show (length gaps - length checked) ++ "; differing from stock " ++ show (length differing))
  if null differing then pure () else exitFailure

-- | A record of the DAT decoded by fflzd.
decode :: FilePath -> U.CompressedRecord -> IO B.ByteString
decode decoder record = do
  temporary <- getTemporaryDirectory
  H.withTemporaryAt temporary "staged-gaps-" $ \directory -> do
    let stream = directory </> "record.bin"
        decoded = directory </> "image.bin"
    B.writeFile stream (B.map complement (U.serializeRecord record))
    (timed, status, out, err) <- H.runBounded 600000000 1048576 decoder
      [stream, "0", decoded, show (U.recDecodedSize (U.recHeader record))] B.empty
    H.ensure (not timed && status == ExitSuccess) ("record decode failed: " ++ C.unpack (out <> err))
    H.readRegular (16 * 1024 * 1024) decoded
