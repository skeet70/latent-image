{-# LANGUAGE OverloadedStrings #-}
-- | The image4 classification over the built bank ELF: the composed render unit's rows form their own
-- class, bound against the ELF; an image without them classifies without it.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Either (isLeft)
import qualified FujiAF.FirstStage as F
import Replacement.ExecutableLoading.Image4Classes
import Replacement.FileService.Native (Extent (..))
import Replacement.FileService.StockRole (retiredRegions)
import Replacement.FixedImage.Record (Image (..), Publication (..))
import qualified Replacement.Saclac.RenderUnit as Unit
import System.Environment (getArgs)
import System.Exit (exitFailure)

check :: String -> Bool -> IO Bool
check label good = do
  putStrLn ((if good then "ok   " else "FAIL ") ++ label)
  pure good

staged :: [Publication] -> B.ByteString
staged rows = BL.toStrict (encode [object ["address" .= address, "old" .= old, "new" .= new] | Publication _ address old new <- rows])

image4 :: [Publication] -> [Publication]
image4 rows = [row | row@(Publication Image4 _ _ _) <- rows]

-- | ELF with every whole symbol name NAME renamed, and whether one was.
renamed :: B.ByteString -> B.ByteString -> (B.ByteString, Bool)
renamed name elf = (B.concat (replace elf), B.isInfixOf needle elf)
 where
  needle = "\0" <> name <> "\0"
  other = "\0" <> B.init name <> "z\0"
  replace bytes = case B.breakSubstring needle bytes of
    (before, after) | B.null after -> [before]
                    | otherwise -> before : other : replace (B.drop (B.length needle) after)

main :: IO ()
main = do
  args <- getArgs
  (elfPath, symbolsPath) <- case args of
    [elfPath', symbolsPath'] -> pure (elfPath', symbolsPath')
    _ -> fail "usage: image4-classes-tests BANK_ELF BANK_SYMBOLS"
  elf <- B.readFile elfPath
  symbols <- B.readFile symbolsPath >>= either fail pure . F.parseSymbols
  unit <- either fail pure (Unit.unitPublications (const Nothing) (fmap F.symbolAddress . F.lookupSymbol symbols))
  let veneers = [Publication Image4 0x0073ac74 0xe92d4010 0xea000001, Publication Image4 0x006ae360 0xe92d4070 0xea000002]
      scanout = [Publication Image4 0x00700000 0xe92d4ff0 0xea000003]
      fileService = [Publication Image4 (extentLow extent) 1 2 | extent <- take 1 retiredRegions]
      plain = veneers ++ scanout ++ fileService
      composed = plain ++ unit
      unitImage4 = image4 unit
      classify render rows = classifyImage4 veneers scanout render (image4 rows)
      outside = Publication Image4 0x0061c400 1 2
      (undefinedFrame, wasDefined) = renamed "rb_render_frame_entry" elf
  results <- sequence
    [ check "the composed image's frame-step row forms the render-unit class"
        (not (null unitImage4) && fmap classRenderUnit (renderUnitRows elf (staged composed) (image4 composed) >>= (`classify` composed)) == Right unitImage4)
    , check "an image4 word outside all five classes is refused"
        (isLeft (renderUnitRows elf (staged (outside : composed)) (image4 (outside : composed)) >>= (`classify` (outside : composed))))
    , check "the frame-step row outside a render-unit class is refused" (isLeft (classify [] composed))
    , check "a render-unit row the ELF does not define is refused"
        (wasDefined && isLeft (renderUnitRows undefinedFrame (staged composed) (image4 composed)))
    , check "an image without unit rows has an empty render-unit class, whatever the ELF defines"
        (fmap classRenderUnit (renderUnitRows undefinedFrame (staged plain) (image4 plain) >>= (`classify` plain)) == Right [])
    ]
  unless (and results) exitFailure
