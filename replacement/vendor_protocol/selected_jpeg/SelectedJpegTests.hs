module Main (main) where

import Codec.Picture (PixelRGB8(..), convertRGB8, decodeJpeg, imageHeight, imageWidth, pixelAt)
import Control.Monad (forM_)
import qualified Data.ByteString as B
import Emulation.JpegCoefficientFixture (colourFixture)
import FujiAF.Host (ensure, withTemporary)
import RafFixtureBytes (exifJpeg, rafOffset, raf)
import System.Environment (getArgs)
import System.FilePath ((</>))
import System.Process (callProcess)

main :: IO ()
main = do
  [probe, mformat, mmd, mcopy] <- getArgs
  withTemporary "mounted-jpeg" $ \dir -> do
    let card = dir </> "fat16.img"
        install name bytes = do
          let src = dir </> name
          B.writeFile src bytes
          callProcess mcopy ["-i", card, src, "::/DCIM/100_FUJI/" ++ name]
        -- Uniform chroma avoids decoder-dependent edge interpolation.
        a = colourFixture 16 16 1 1 (\x _ -> (if x == 0 then 32 else 192,128,128))
        b = colourFixture 32 32 2 2 (\_ y -> (if y == 0 then 96 else 160,128,192))
        -- One legal COM forces two mounted reads without changing any pixels.
        pad n jpeg = B.take 2 jpeg <> B.pack [255,254,fromIntegral ((n+2) `div` 256),fromIntegral (n+2)]
                     <> B.replicate n 36 <> B.drop 2 jpeg
        -- A synthetic TIFF IFD0 SHORT orientation outside the EXIF domain.
        invalidOrientation = B.pack [255,225,0,34,69,120,105,102,0,0,73,73,42,0,8,0,0,0,
                                     1,0,18,1,3,0,1,0,0,0,9,0,0,0,0,0,0,0]
        padded = pad 4096 (B.take 2 b <> invalidOrientation <> B.drop 2 b)
        thumbnail = colourFixture 8 8 1 1 (\_ _ -> (80,192,128))
        -- The second 4 KiB reader chunk crosses a new sector, so denying its
        -- lower read cannot be hidden by the preceding partial sector's cache.
        embedded = exifJpeg (pad 5120 a) 80 (fromIntegral (B.length thumbnail)) thumbnail
        suffix = B.replicate (2*1024*1024) 0xd3
        oracle name encoded = do
          im <- either fail (pure . convertRGB8) (decodeJpeg encoded)
          let rgb (PixelRGB8 r g bl) = [r,g,bl]
          B.writeFile (dir </> name) $ B.pack $ concat [rgb (pixelAt im x y) | y <- [0..imageHeight im-1], x <- [0..imageWidth im-1]]
        sos = B.pack [255,218]
        (header, scan) = B.breakSubstring sos b
        len = fromIntegral (B.index scan 2) * 256 + fromIntegral (B.index scan 3)
        early = header <> B.take (2+len+1) scan <> B.pack [255,217]
        earlyEmbedded = exifJpeg early 80 (fromIntegral (B.length thumbnail)) thumbnail
        (prefix, sof) = B.breakSubstring (B.pack [255,192]) b
        changedSOF size = prefix <> B.take 5 sof <> size <> B.drop 9 sof
    callProcess mformat ["-i",card,"-C","-t","256","-h","4","-n","32","-c","1","::"]
    forM_ ["::/DCIM", "::/DCIM/100_FUJI"] $ \d -> callProcess mmd ["-i",card,d]
    ensure (B.length scan > 2+len+4 && not (B.null sof)) "expected baseline SOF and complete scan"
    oracle "a.rgb" a
    oracle "b.rgb" b
    ensure (B.take (B.length thumbnail) (B.drop 92 embedded) == thumbnail) "nested EXIF thumbnail bytes"
    oracle "thumb.rgb" thumbnail
    forM_ [("DSCF0001.JPG", a), ("DSCF0002.JPG", padded), ("DSCF0002.RAF", b),
           ("DSCF0003.JPG", early), ("DSCF0004.JPG", B.take (B.length b-2) b),
           ("DSCF0005.JPG", prefix <> B.pack [255,194] <> B.drop 2 sof),
           ("DSCF0006.JPG", changedSOF (B.pack [32,1,0,32])),
           ("DSCF0007.JPG", b), ("DSCF0007.RAF", raf (B.length embedded) embedded suffix),
           ("DSCF0008.RAF", raf (B.length embedded+1) embedded B.empty),
           ("DSCF0009.RAF", raf 0 embedded B.empty),
           ("DSCF0010.RAF", raf (B.length earlyEmbedded) earlyEmbedded B.empty)] $ uncurry install
    callProcess probe [card, dir </> "a.rgb", dir </> "b.rgb", show (B.length padded),
                       dir </> "thumb.rgb", show rafOffset, show (B.length embedded)]
