-- | Media, section-table and strict-decode access to an X-M1 1.50-family DAT, shared by the
-- RAM-image builders.
module FirmwareComponents
  ( DecoderExecutable (..), RegionBytes (..), LiveTable (..), WordPatch (..)
  , mediaSlice, replaceWords, segmentEntry, validateMediaLayout, liveTable, decodeComponent
  ) where

import Data.Bits (complement)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.List (nub, sortOn)
import Data.Word (Word32)
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import RecoveryFirmware
import System.Exit (ExitCode (..))
import System.FilePath ((</>))

newtype DecoderExecutable = DecoderExecutable FilePath
newtype RegionBytes = RegionBytes Int deriving (Eq, Show)
-- | The bound section table with the preloaded flag `0x61c008` set, its plain-image destination and length.
data LiveTable = LiveTable B.ByteString RamAddress RegionBytes
data WordPatch = WordPatch FileOffset Word32

mediaSlice :: Firmware -> FileOffset -> ByteCount -> IO B.ByteString
mediaSlice firmware offset count = B.map complement <$> slice (firmwareMain firmware) offset count

replaceWords :: [WordPatch] -> B.ByteString -> B.ByteString
replaceWords patches bytes = B.concat (pieces 0 (sortOn position patches))
  where
    position (WordPatch (FileOffset offset) _) = offset
    pieces cursor [] = [B.drop cursor bytes]
    pieces cursor (WordPatch (FileOffset offset) value:rest) =
      B.take (offset-cursor) (B.drop cursor bytes) : U.putWord32 value : pieces (offset+4) rest

segmentEntry :: Firmware -> SegmentKind -> IO U.SegmentEntry
segmentEntry firmware kind = case [entry | Segment candidate entry <- firmwareSegments firmware, candidate == kind] of
  [entry] -> pure entry
  _ -> H.failH "Missing or ambiguous firmware segment"

validateMediaLayout :: Firmware -> IO ()
validateMediaLayout firmware = do
  let ranges = (0,0x80000) : (0x140000,0x400) : [(fromIntegral (U.segFlash e),fromIntegral (U.segFlashLen e)) | Segment _ e <- firmwareSegments firmware]
      ordered = sortOn fst ranges :: [(Integer,Integer)]
  H.ensure (all (\(a,n) -> n > 0 && a+n <= fromIntegral (B.length (firmwareMain firmware))) ordered) "Empty or unbounded firmware media range"
  H.ensure (and [a+n <= b | ((a,n),(b,_)) <- zip ordered (drop 1 ordered)]) "Overlapping firmware media components"

liveTable :: Firmware -> IO LiveTable
liveTable firmware = do
  table <- mediaSlice firmware (FileOffset 0x140000) (ByteCount 0x400)
  let word = U.word32At table
      pointer offset = do
        let address = word offset
        H.ensure (address >= 0x4061c010 && address < 0x4061c400 && address `mod` 4 == 0) "Section-table pointer is outside its bound table"
        pure (fromIntegral (address-0x4061c000))
  entries <- pointer 0
  extentDescriptor <- pointer 4
  publication <- pointer 12
  H.ensure (entries == 0x40 && word 8 == 0) "Unrecognized native section-table header"
  H.ensure (word publication == 0x1234) "Unrecognized native publication structure"
  _ <- slice table (FileOffset publication) (ByteCount 32)
  _ <- slice table (FileOffset extentDescriptor) (ByteCount 12)
  extents <- pointer extentDescriptor
  let destination = word (extentDescriptor+4)
      plainLength = word (extentDescriptor+8)
      walk offset acc = do
        H.ensure (offset+4 <= B.length table) "Unterminated plain-image extent list"
        if word offset == 0xffffffff then pure (reverse acc,offset+4) else do
          _ <- slice table (FileOffset offset) (ByteCount 24)
          let ident = word offset
              base = word (offset+4)
              count = word (offset+8)
          H.ensure (count > 0 && base >= destination && toInteger base+toInteger count <= toInteger destination+toInteger plainLength) "Plain-image extent is outside its declared window"
          H.ensure (word (offset+12) == 0 && word (offset+16) == 0) "Unrecognized or already-published plain-image extent"
          walk (offset+24) ((ident,base,count):acc)
  (runs,extentEnd) <- walk extents []
  H.ensure (not (null runs) && length (nub [ident | (ident,_,_) <- runs]) == length runs) "Empty or ambiguous plain-image extent list"
  let sortedRuns = sortOn (\(_,base,_) -> base) runs
  H.ensure (and [toInteger a+toInteger n <= toInteger b | ((_,a,n),(_,b,_)) <- zip sortedRuns (drop 1 sortedRuns)]) "Overlapping plain-image extents"
  let structures = sortOn fst [(0,16),(entries,8*36+4),(publication,32),(extentDescriptor,12),(extents,extentEnd-extents)]
      end = maximum [a+n | (a,n) <- structures]
      used index = any (\(a,n) -> index >= a && index < a+n) structures
  H.ensure (and [a+n <= b | ((a,n),(b,_)) <- zip structures (drop 1 structures)]) "Overlapping section-table structures"
  H.ensure (all (\index -> used index || B.index table index == 0) [0..B.length table-1]) "Unbound nonzero section-table fields"
  pure (LiveTable (replaceWords [WordPatch (FileOffset 8) 1] (B.take end table)) (RamAddress destination) (RegionBytes (fromIntegral plainLength)))

decodeComponent :: DecoderExecutable -> FilePath -> Firmware -> SegmentKind -> IO (RamAddress,B.ByteString)
decodeComponent (DecoderExecutable decoder) work firmware kind = do
  entry <- segmentEntry firmware kind
  H.ensure (U.segFlag entry == 1 && U.segWord7 entry == 0x20) "Unrecognized compressed component declaration"
  H.ensure (U.segFlashLen entry >= 20) "Truncated compressed frame"
  bytes <- mediaSlice firmware (FileOffset (fromIntegral (U.segFlash entry))) (ByteCount 20)
  let outputSize = U.word32At bytes 0
      total = U.word32At bytes 4
      stem = "segment-" ++ show (fromEnum kind)
      input = work </> stem ++ ".frame"
      output = work </> stem ++ ".decoded"
  H.ensure (outputSize > 0 && outputSize <= 16*1024*1024 && total >= 20 && total <= U.segFlashLen entry && total <= 8*1024*1024 && U.word32At bytes 8 == (total+0x3fff) `div` 0x4000 && U.word32At bytes 12 == 0x4000 && U.word32At bytes 16 == 4) "Invalid compressed frame header"
  frame <- mediaSlice firmware (FileOffset (fromIntegral (U.segFlash entry))) (ByteCount (fromIntegral total))
  B.writeFile input frame
  (limited,code,_,err) <- H.runBounded 30000000 65536 decoder [input,"0",output,show outputSize] B.empty
  H.ensure (not limited && code == ExitSuccess) ("Strict component decode refused: " ++ BC.unpack err)
  decoded <- H.readRegular (fromIntegral outputSize) output
  H.ensure (B.length decoded == fromIntegral outputSize) "Strict decode output length mismatch"
  pure (RamAddress (U.segLoad entry),decoded)
