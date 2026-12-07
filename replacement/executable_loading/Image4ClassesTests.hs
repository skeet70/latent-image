{-# LANGUAGE OverloadedStrings #-}
-- | The image4 classification over the built bank ELF: the composed render unit's rows and the heap-extend
-- branch form their own classes, bound against the ELF; an image without them classifies without them.
module Main (main) where

import Control.Monad (unless)
import Data.Bits ((.&.), (.|.))
import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Either (isLeft)
import Data.Word (Word32)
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
  heapExtend <- either fail pure (F.symbolAddress <$> F.lookupSymbol symbols "xm1_saclac_heap_extend")
  let veneers = [Publication Image4 0x0073ac74 0xe92d4010 0xea000001, Publication Image4 0x006ae360 0xe92d4070 0xea000002]
      scanout = [Publication Image4 0x00700000 0xe92d4ff0 0xea000003]
      fileService = [Publication Image4 (extentLow extent) 1 2 | extent <- take 1 retiredRegions]
      heapRow target = Publication Image4 0x0072b110 0xe52db004 (branch 0x0072b110 target)
      plain = veneers ++ scanout ++ fileService
      composed = plain ++ unit ++ [heapRow heapExtend]
      unitImage4 = image4 unit
      bound elfBytes rows = do
        render <- renderUnitRows elfBytes (staged rows)
        heap <- heapBreakRows elfBytes (image4 rows)
        classifyImage4 (Expected veneers scanout render heap) (image4 rows)
      outside = Publication Image4 0x0061c400 1 2
      (undefinedFrame, frameDefined) = renamed "rb_render_frame_entry" elf
      (undefinedHeap, heapDefined) = renamed "xm1_saclac_heap_extend" elf
      wrongHeap = plain ++ unit ++ [heapRow (heapExtend + 4)]
      withoutFrame = plain ++ [row | row@(Publication _ at _ _) <- unit, at /= 0x006d7920] ++ [heapRow heapExtend]
  results <- sequence
    [ check "the composed image's frame-step row forms the render-unit class"
        (not (null unitImage4) && fmap classRenderUnit (bound elf composed) == Right unitImage4)
    , check "the composed image's heap-extend branch forms the heap-break class"
        (fmap classHeapBreak (bound elf composed) == Right [heapRow heapExtend])
    , check "an image4 word outside all six classes is refused" (isLeft (bound elf (outside : composed)))
    , check "the frame-step row outside a render-unit class is refused"
        (isLeft (classifyImage4 (Expected veneers scanout [] [heapRow heapExtend]) (image4 composed)))
    , check "a render-unit row the ELF does not define is refused"
        (frameDefined && isLeft (renderUnitRows undefinedFrame (staged composed)))
    , check "an image publishing the unit's image-5 and plain rows without the frame step is refused"
        (all (`notElem` unit) (image4 withoutFrame) && isLeft (bound elf withoutFrame))
    , check "a heap row branching past the ELF's xm1_saclac_heap_extend is refused" (isLeft (bound elf wrongHeap))
    , check "a heap row the ELF does not define is refused" (heapDefined && isLeft (heapBreakRows undefinedHeap (image4 composed)))
    , check "an image without heap rows has an empty heap-break class, whatever the ELF defines"
        (fmap classHeapBreak (bound undefinedHeap (plain ++ unit)) == Right [])
    , check "an image without unit or heap rows has empty render-unit and heap-break classes"
        (fmap (\classes -> (classRenderUnit classes, classHeapBreak classes)) (bound undefinedFrame plain) == Right ([], []))
    ]
  unless (and results) exitFailure

-- | The A32 `b` at SITE to TARGET.
branch :: Word32 -> Word32 -> Word32
branch site target = 0xea000000 .|. (fromInteger ((toInteger target - toInteger site - 8) `div` 4) .&. 0xffffff)
