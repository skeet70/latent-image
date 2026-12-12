{-# LANGUAGE OverloadedStrings #-}
-- | stock-entries: writes replacement/stock-entries.json from the private stock images and the x70view
-- decomp index. Every stock code address a linked image of the manifest references (its reference set
-- with the constants its declared dispatcher calls carry) or a row declares becomes an entry when it is
-- the start of its function-range row and the row's sha256 is the pinned bytes' digest; the stock words
-- of declared code exceptions are recorded. Addresses that fail are listed on stderr and left out, so the
-- gate refuses them.
module Main (main) where

import qualified ArmElf as E
import Data.Bits ((.&.), (.|.), popCount, shiftL, shiftR, testBit)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import Data.List (sortOn)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32, Word8)
import qualified Emulation.Sha256 as SHA
import qualified FujiAF.Host as H
import qualified LinkedReferences
import ShimCatalog
import StockEntries
import System.Environment (getArgs)
import System.FilePath ((</>))
import System.IO (hPutStrLn, stderr)

-- | The pinned stock images, relative to the stock directory, with their load addresses.
images :: [(FilePath,Word32)]
images = [("lz/id4-0061c400.bin",0x61c400),("lz/id5-00bf1a00.bin",0xbf1a00),("lz/plain-01100000.bin",0x1100000),("decode/loader-40000.bin",0x40000),("decode/loader-d0000.bin",0xd0000)]

data Range = Range {section :: String, start :: Word32, size :: Word32, sha :: String, name :: String}

main :: IO ()
main = do
  arguments <- getArgs
  (root,manifestPath,indexPath,stockDir,commit,output) <- case arguments of
    ["--catalog",r,"--images",m,"--index",i,"--stock",s,"--decomp-commit",c,"--output",o] -> pure (r,m,i,s,c,o)
    _ -> H.failH "usage: stock-entries --catalog ROOT --images MANIFEST --index TSV --stock DIR --decomp-commit SHA --output PATH"
  units <- loadUnits root
  Manifest manifest _ <- readJson (root </> manifestPath)
  index <- map (splitTabs . C.unpack) . C.lines <$> B.readFile indexPath
  let ranges = sortOn start [Range s (read a) (read n) h nm | ("range":_:s:_:a:n:h:nm:_) <- index]
      status = M.fromListWith merge [(read a :: Word32,s) | ("def":_:_:_:_:a:_:_:_:_:_:s:_) <- index, all (`elem` ['0'..'9']) a, not (null a)]
      merge new old | "nonmatching" `elem` [new,old] = "nonmatching" | "exact" `elem` [new,old] = "exact" | otherwise = new
      -- The stock code ranges: the function-range rows, contiguous rows merged; a gap between rows is no code range.
      codeRanges = reverse (foldl (\merged r -> case merged of
        CodeRange s a b : rest | start r <= b -> CodeRange s a (max b (start r + size r)) : rest
        _ -> CodeRange (section r) (start r) (start r + size r) : merged) [] ranges)
  stock <- mapM (\(path,base) -> (,) base <$> B.readFile (stockDir </> path)) images
  let bytesAt :: Word32 -> Word32 -> Maybe B.ByteString
      bytesAt address count = case [B.take (fromIntegral count) (B.drop (fromIntegral (address - base)) bytes) | (base,bytes) <- stock, address >= base, toInteger address + toInteger count <= toInteger base + toInteger (B.length bytes)] of
        found : _ -> Just found
        [] -> Nothing
      wordAt address = (\b -> foldr (\byte acc -> acc `shiftL` 8 .|. fromIntegral byte) 0 (B.unpack b)) <$> bytesAt address 4
      code = inCode (M.fromList [(a,b) | CodeRange _ a b <- codeRanges])
      evidences = [evidence | unit <- units, row <- unitRows unit, evidence <- rowEvidence row]
      exceptions = concatMap evidenceCodeExceptions evidences
  referenced <- fmap S.unions $ mapM (\image -> do
    bytes <- B.readFile (root </> let ContractPath p = imageElf image in p)
    elf <- either H.failH pure (E.parseElf bytes)
    let mine = [evidence | evidence <- evidences, evidenceImage evidence == Just (imageId image)]
    set <- either H.failH pure (LinkedReferences.referenceSet (concatMap evidenceDispatchers mine) (concatMap evidenceSiteExceptions mine) elf)
    pure (S.filter (not . LinkedReferences.ownExtent elf) set)) manifest
  let declared = S.fromList [address | evidence <- evidences, GuestAddress address <- evidenceTargets evidence]
      excepted = S.fromList (concatMap exceptionAddresses exceptions)
      -- A code exception's own address is no entry candidate; a guard continuation's site stays one, its word
      -- recorded with the address's.
      own = S.fromList (map exceptionAddress exceptions)
      candidates = S.toList (S.filter (\a -> code a && not (S.member a own)) (S.union referenced declared))
      judged = [(address,entry address) | address <- candidates]
      entry address = case [r | r <- ranges, start r <= address, address < start r + size r] of
        r : _ | start r /= address -> Left ("not the start of " ++ name r ++ " at " ++ hexWord (start r))
              | Just bytes <- bytesAt (start r) (size r), SHA.sha256Hex (SHA.sha256 bytes) == sha r ->
                  Right (Entry address (name r) (M.findWithDefault "no-C" address status) (size r) (sha r) (stackWords (B.unpack bytes)))
              | otherwise -> Left ("bytes differ from the range row of " ++ name r)
        [] -> Left "in no range row"
  mapM_ (\(address,why) -> hPutStrLn stderr ("stock-entries: " ++ hexWord address ++ ": " ++ why)) [(a,w) | (a,Left w) <- judged]
  sources <- mapM (\(path,base) -> (\bytes -> Source path base (SHA.sha256Hex (SHA.sha256 bytes))) <$> B.readFile (stockDir </> path)) images
  let words' = [(address,word) | address <- S.toList excepted, Just word <- [wordAt address]]
  L.writeFile output (render (StockEntries "replacement/shim_check:stock-entries" commit sources codeRanges [e | (_,Right e) <- judged] words'))
  where
    splitTabs = splitOn '\t'
    splitOn c s = case break (== c) s of (a,_:rest) -> a : splitOn c rest; (a,[]) -> [a]
    exceptionAddresses exception = case exception of
      GuardContinuation address site -> [address,site]
      PatchSite address _ -> [address]
      CodeAsData address -> [address]

-- | The stack argument words a function reads. Its prologue (`push {...}` or `str lr, [sp, #-4]!`,
-- then `add r11, sp, #i` and `sub sp, sp, #m` in either order) fixes where entry sp lies relative to
-- r11 and sp; a load through r11 or sp at or above entry sp reads argument word 4 + offset / 4 (ldrd
-- one more). With no such load, at most the four register words.
stackWords :: [Word8] -> Int
stackWords bytes = if deepest < 0 then 4 else 4 + deepest `div` 4 + 1
  where
    instructions = wordsOf bytes
    wordsOf (a:b:c:d:rest) = (fromIntegral a .|. fromIntegral b `shiftL` 8 .|. fromIntegral c `shiftL` 16 .|. fromIntegral d `shiftL` 24 :: Word32) : wordsOf rest
    wordsOf _ = []
    (pushed,body) = case instructions of
      first : rest | first .&. 0xffff0000 == 0xe92d0000 -> (4 * popCount (first .&. 0xffff),rest)
                   | first == 0xe52de004 -> (4,rest)
      _ -> (0,instructions)
    prologue = take 2 body
    framePointer = [pushed - immediate x | x <- prologue, x .&. 0xfffff000 == 0xe28db000]
    frame = sum [immediate x | x <- prologue, x .&. 0xfffff000 == 0xe24dd000]
    immediate x = let value = x .&. 0xff; rotation = fromIntegral (((x `shiftR` 8) .&. 0xf) * 2) in fromIntegral (if rotation == 0 then value else (value `shiftR` rotation) .|. (value `shiftL` (32 - rotation))) :: Int
    deepest = maximum (-1 : [offset | x <- instructions, Just offset <- [argumentLoad x]])
    argumentLoad x
      | x .&. 0x0f200000 == 0x05000000, testBit x 23, testBit x 20 = through ((x `shiftR` 16) .&. 0xf) (fromIntegral (x .&. 0xfff)) 0
      | x .&. 0x0f600090 == 0x01400090, testBit x 23, x .&. 0x60 /= 0, testBit x 20 || dual = through ((x `shiftR` 16) .&. 0xf) (fromIntegral (((x `shiftR` 4) .&. 0xf0) .|. (x .&. 0xf))) (if dual then 4 else 0)
      | otherwise = Nothing
      where dual = x .&. 0x0e1000f0 == 0x000000d0
    through base offset extra = case (base,framePointer) of
      (11,fp : _) | offset - fp >= 0 -> Just (offset - fp + extra)
      (13,_) | offset - pushed - frame >= 0 -> Just (offset - pushed - frame + extra)
      _ -> Nothing
