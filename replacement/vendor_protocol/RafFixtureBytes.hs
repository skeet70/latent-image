module RafFixtureBytes (exifJpeg, rafOffset, raf) where

import qualified Data.ByteString as B
import qualified Data.ByteString.Builder as BB
import qualified Data.ByteString.Lazy as L
import Data.Word (Word16, Word32)

strict :: BB.Builder -> B.ByteString
strict = L.toStrict . BB.toLazyByteString

tag :: Word16 -> Word16 -> Word32 -> BB.Builder
tag code kind value = BB.word16LE code <> BB.word16LE kind <> BB.word32LE 1 <> BB.word32LE value

-- EXIF TIFF little-endian IFD0 (offset 8), IFD1 (offset 38), and optional
-- JPEG-compressed thumbnail bytes (offset 80). The IFD0 dimensions are
-- deliberately different from the embedded JPEG SOF dimensions.
exifJpeg :: B.ByteString -> Word32 -> Word32 -> B.ByteString -> B.ByteString
exifJpeg jpeg thumbnailOffset thumbnailLength thumbnail =
  let tiff = strict (BB.byteString (B.pack [73,73,42,0]) <> BB.word32LE 8 <>
               BB.word16LE 2 <> tag 0x100 4 4896 <> tag 0x101 4 3264 <> BB.word32LE 38 <>
               BB.word16LE 3 <> tag 0x103 3 6 <> tag 0x201 4 thumbnailOffset <>
               tag 0x202 4 thumbnailLength <> BB.word32LE 0 <> BB.byteString thumbnail)
      app1 = B.concat [B.pack [255,225], strict (BB.word16BE (fromIntegral (B.length tiff + 8))),
                         B.pack [69,120,105,102,0,0], tiff]
  in B.concat [B.take 2 jpeg, app1, B.drop 2 jpeg]

rafOffset :: Int
rafOffset = 525

-- Synthetic RAF container: public CCD-RAW signature, big-endian embedded
-- JPEG offset/length at 0x54/0x58. Nonzero prefix and trailing sentinel
-- exercise exact byte boundaries; there is no sensor data or camera capture.
raf :: Int -> B.ByteString -> B.ByteString -> B.ByteString
raf declared jpeg suffix = B.concat
  [B.pack [70,85,74,73,70,73,76,77,67,67,68,45,82,65,87,32], B.replicate (0x54 - 16) 0,
   strict (BB.word32BE (fromIntegral rafOffset) <> BB.word32BE (fromIntegral declared)),
   B.replicate (rafOffset - 0x5c) 0xd3, jpeg, suffix]
