-- | Census of floating-point words on handler paths. A cp10/cp11 word (VFP) or an Advanced SIMD word run on an IRQ,
-- tick or fault path takes the lazy-VFP trap with TPIDRURW bit 31 set, which `vfp_switch_owner` (0x42420/0xd2420)
-- treats as fatal, or runs on the interrupted task's VFP state when FPEXC.EN is already set.
module VfpCensus
  ( floatingWord
  , Unit (..)
  , Census (..)
  , readCensus
  , refuseThumb
  , admitThumb
  , censusLines
  ) where

import qualified A32
import qualified ArmElf as ELF
import Control.Monad (forM_, unless)
import Data.Bits (shiftR, (.&.))
import qualified Data.ByteString as B
import Data.List (sortOn)
import Data.Ord (Down (..))
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex, showHex)
import qualified StockStack as SS

-- | A32 words in coprocessor space naming coprocessor 10 or 11, and the unconditional-space Advanced SIMD
-- data-processing and element load/store groups.
floatingWord :: Word32 -> Bool
floatingWord word
  | word `shiftR` 28 == 0xf = word .&. 0x0e000000 == 0x02000000 || word .&. 0x0f100000 == 0x04000000
  | otherwise = word .&. 0x0e000e00 == 0x0c000a00 || word .&. 0x0f000e00 == 0x0e000a00

-- | An owned unit's code extent [start, end).
data Unit = Unit String Word32 Word32

-- | Units, and gates: entries whose direct-branch sites inside each root's closure are listed.
data Census = Census [Unit] [Word32]

-- | Lines "NAME START END" for units, "gate ADDRESS" for gates (hex), "elf PATH" for the ELFs the units come from and
-- "thumb PATH START END" for one whose code in [START, END) is declared Thumb. Fails on Thumb code outside a declared
-- extent and on a floating-point instruction inside it.
readCensus :: FilePath -> IO Census
readCensus path = do
  rows <- map words . lines <$> readFile path
  forM_ [file | ["elf", file] <- rows] $ \file ->
    B.readFile file >>= either (fail . ((file ++ ": ") ++)) pure . (\bytes -> ELF.parseElf bytes >>= refuseThumb)
  forM_ [(file, parse start, parse end) | ["thumb", file, start, end] <- rows] $ \(file, start, end) ->
    B.readFile file >>= either (fail . ((file ++ ": ") ++)) pure . (\bytes -> ELF.parseElf bytes >>= admitThumb start end)
  pure (Census [Unit name (parse start) (parse end) | [name, start, end] <- rows] [parse at | ["gate", at] <- rows])
  where
    parse text = case readHex (dropWhile (`elem` ("0x" :: String)) text) of
      [(n, "")] -> n
      _ -> error ("bad hex " ++ text)

-- | `floatingWord` reads A32 words.
refuseThumb :: ELF.Elf -> Either String ()
refuseThumb elf = maybe (Right ()) (\address -> Left ("Thumb code at " ++ hex address ++ ": the census reads A32 words")) (ELF.thumbCode elf)

-- | Admits Thumb code in [start, end), which must end its section, when no halfword there starts a coprocessor or Advanced
-- SIMD instruction. A second halfword that looks like one is refused too.
admitThumb :: Word32 -> Word32 -> ELF.Elf -> Either String ()
admitThumb start end elf = do
  refuseThumb elf { ELF.elfSymbols = [s | s <- ELF.elfSymbols elf, let at = ELF.symbolValue s .&. 0xfffffffe, at < start || at >= end] }
  unless (or [ELF.sectionExecutable s && ELF.sectionAddress s <= start && start < end && end == ELF.sectionAddress s + ELF.sectionSize s | s <- ELF.elfSections elf])
    (Left ("the declared Thumb code at " ++ hex start ++ " does not end an executable section"))
  forM_ [start, start + 2 .. end - 2] $ \at -> case (ELF.byteAt elf at, ELF.byteAt elf (at + 1)) of
    (Just low, Just high) | not (floatingHalf (fromIntegral high * 0x100 + fromIntegral low)) -> Right ()
    _ -> Left ("a floating-point instruction or no code at " ++ hex at ++ " in declared Thumb code")
  where
    floatingHalf :: Word32 -> Bool
    floatingHalf half = half .&. 0xec00 == 0xec00 || half .&. 0xff10 == 0xf900

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

-- | One `vfp_root` line per root; one `vfp_hit` line per floating-point word a root's walk decoded or refused at,
-- with the walked entries whose closures hold it, largest closure first; one `vfp_gate` line per root and gate the
-- root's closure branches to, with the branch sites; and one `vfp_unit` line per unit: floating-point words in its
-- extent (literal words matching the encodings included) and how many any root reached.
censusLines :: SS.StockCode -> (Word32 -> Either SS.StackRefusal SS.StackReport) -> Census
  -> [(String, Word32, Either SS.StackRefusal SS.StackReport)] -> [String]
censusLines code walk (Census units gates) results = rootLines ++ hitLines ++ gateLines ++ unitLines
  where
    floatingAt address = maybe False floatingWord (SS.codeWord code address)
    hitsOf result = case result of
      Right report -> [h | h <- S.toList (SS.reportVisited report), floatingAt h]
      Left (SS.Refusal at _) | floatingAt at -> [at]
      Left _ -> []
    rootLines =
      [ unwords ["vfp_root", name, hex entry] ++ " " ++ case result of
          Right report -> "visited=" ++ show (S.size (SS.reportVisited report)) ++ " hits=" ++ show (length (hitsOf result))
            ++ " supplied=" ++ unwords (map hex (SS.reportSupplied report))
          Left refusal -> "refused " ++ show refusal ++ " hits=" ++ show (length (hitsOf result))
      | (name, entry, result) <- results ]
    hitLines =
      [ unwords (["vfp_hit", name, hex at, maybe "?" hex (SS.codeWord code at), "unit=" ++ unitOf at, "chain="] ++ map hex (chainTo result at))
      | (name, _, result) <- results, at <- hitsOf result ]
    chainTo result at = case result of
      Right report ->
        map fst (sortOn (Down . snd) [ (e, S.size visited) | e <- SS.reportEntered report, Right r <- [walk e]
                                     , let visited = SS.reportVisited r, S.member at visited ])
      Left _ -> []
    gateLines =
      [ unwords (["vfp_gate", name, hex gate] ++ map hex sites)
      | (name, _, Right report) <- results, gate <- gates
      , let sites = [a | a <- S.toList (SS.reportVisited report), Just w <- [SS.codeWord code a], A32.Branch _ _ t <- [A32.decode a w], t == gate]
      , not (null sites) ]
    unitOf at = case [name | Unit name low high <- units, low <= at, at < high] of
      name : _ -> name
      [] -> "none"
    reached = S.unions [S.fromList (hitsOf result) | (_, _, result) <- results]
    unitLines =
      [ unwords ["vfp_unit", name, hex low, hex high, "words=" ++ show (length inUnit), "reachable=" ++ show (length (filter (`S.member` reached) inUnit))]
      | Unit name low high <- units, let inUnit = [a | a <- [low, low + 4 .. high - 4], floatingAt a] ]
