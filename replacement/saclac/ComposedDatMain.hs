-- | composed-dat FFLZD DAT: decodes the DAT's image 5 and prints `composed` when it carries a published word at every
-- render unit row inside image 5, or `plain` when it holds each row's stock word. A DAT with only some rows published
-- is refused.
module Main (main) where

import Data.Bits (complement)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import Numeric (showHex)
import qualified Replacement.Saclac.RenderUnit as Unit
import System.Directory (getTemporaryDirectory)
import System.Environment (getArgs)
import System.Exit (ExitCode (..))
import System.FilePath ((</>))

main :: IO ()
main = do
  arguments <- getArgs
  (decoder, datPath) <- case arguments of
    [decoder, datPath] -> pure (decoder, datPath)
    _ -> H.failH "usage: composed-dat FFLZD DAT"
  dat <- H.readRegular (64 * 1024 * 1024) datPath
  parts <- either H.failH (pure . U.parsedParts) (U.parseContainer dat)
  base <- case [U.segLoad entry | entry <- U.partSegments parts, U.segId entry == 5] of
    [load] -> pure load
    _ -> H.failH "the DAT has no single image 5 segment"
  let record = U.partRecord5 parts
  temporary <- getTemporaryDirectory
  image <- H.withTemporaryAt temporary "composed-dat-" $ \directory -> do
    let stream = directory </> "record5.bin"
        decoded = directory </> "image5.bin"
    B.writeFile stream (B.map complement (U.serializeRecord record))
    (timed, status, out, err) <- H.runBounded 600000000 1048576 decoder
      [stream, "0", decoded, show (U.recDecodedSize (U.recHeader record))] B.empty
    H.ensure (not timed && status == ExitSuccess) ("image 5 decode failed: " ++ C.unpack (out <> err))
    H.readRegular (64 * 1024 * 1024) decoded
  let end = toInteger base + toInteger (B.length image)
      rows = [row | row <- Unit.unitRows, Unit.rowAddress row >= base, toInteger (Unit.rowAddress row) + 4 <= end]
      published = [row | row <- rows, U.word32At image (fromIntegral (Unit.rowAddress row - base)) /= Unit.rowStock row]
  H.ensure (not (null rows)) "no render unit row lies in image 5"
  if null published
    then putStrLn "plain"
    else if length published == length rows
      then putStrLn "composed"
      else H.failH ("image 5 publishes only some render unit rows: "
        ++ unwords ["0x" ++ showHex (Unit.rowAddress row) "" | row <- published])
