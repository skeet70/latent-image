{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
-- The part of the stock program one case maps: the direct-branch closure of its entry, then each
-- function or page its own run asked for. The native contract allows 8 MiB and 512 functions.
module StageMemory
  ( parseFunctionIndex
  , CodeImage (..)
  , Program (..)
  , ProgramSide (..)
  , functionHolding
  , programWord
  , branchTarget
  , branchClosure
  , Demand (..)
  , Mapping (..)
  , emptyMapping
  , addDemand
  , demanded
  , Segment (..)
  , Permission (..)
  , segments
  , declaredFunctions
  , deviceRegister
  , ramPage
  ) where

import Data.Bits ((.&.), complement, shiftL, shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Int (Int32)
import qualified Data.List as L
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Maybe (isJust)
import Data.Word (Word32)
import Scenarios (Address (..), Patch (..))

-- Function sizes by start address, from the `range` rows of the decomp index: unit, image, hex
-- address, address, size, SHA-256, name.
parseFunctionIndex :: B.ByteString -> Either String (M.Map Word32 Int)
parseFunctionIndex bytes = M.fromList <$> traverse row (BC.lines bytes)
 where
  row line = case BC.split '\t' line of
    ("range":_:_:_:start:size:_)
      | Just (address,"") <- BC.readInt start, Just (count,"") <- BC.readInt size -> Right (fromIntegral address,count)
    _ -> Left "malformed range row"

data CodeImage = CodeImage { imageBase :: Word32, imageBytes :: B.ByteString }

data ProgramSide = StockSide | OwnedSide deriving (Eq, Show)

-- Functions by start address. The owned program is the candidate's functions and the stock ones.
data Program = Program
  { programSide :: ProgramSide
  , programImages :: [CodeImage]
  , programFunctions :: M.Map Word32 Int
  -- Nothing: device registers refuse. Otherwise they read back what was last written, and zero
  -- before that; a reset bit reads as set again after this many reads.
  , programRegisters :: Maybe Int
  }

imageHolding :: Program -> Word32 -> Maybe CodeImage
imageHolding program address = case [image | image <- programImages program,address >= imageBase image,toInteger address < toInteger (imageBase image) + toInteger (B.length (imageBytes image))] of
  image:_ -> Just image
  [] -> Nothing

imageSlice :: Program -> Word32 -> Int -> B.ByteString
imageSlice program address size = case imageHolding program address of
  Just image -> let bytes = B.take size (B.drop (fromIntegral (address - imageBase image)) (imageBytes image)) in bytes <> B.replicate (size - B.length bytes) 0
  Nothing -> B.replicate size 0

programWord :: Program -> Word32 -> Word32
programWord program address = sum [fromIntegral byte `shiftL` (8*index) | (index,byte) <- zip [0..] (B.unpack (imageSlice program address 4))]

-- The indexed function holding the address. An address the index leaves out starts a function
-- of its own, up to the next indexed one.
functionHolding :: Program -> Word32 -> Maybe (Word32,Int)
functionHolding program address
  | address .&. 3 /= 0 = Nothing
  | otherwise = case (M.lookupLE address (programFunctions program),M.lookupGT address (programFunctions program),imageHolding program address) of
      (Just (start,size),_,_) | toInteger address < toInteger start + toInteger size -> Just (start,size)
      (_,Just (next,_),Just _) | next - address <= 0x4000 -> Just (address,fromIntegral (next - address))
      _ -> Nothing

branchTarget :: Word32 -> Word32 -> Maybe Word32
branchTarget pc instruction
  | instruction .&. 0xfe000000 == 0xfa000000 = Nothing
  | instruction .&. 0x0e000000 == 0x0a000000 = Just (pc + 8 + fromIntegral displacement)
  | otherwise = Nothing
 where displacement = (fromIntegral (instruction `shiftL` 8) :: Int32) `shiftR` 6

-- Breadth first, so the bound keeps the functions nearest the roots.
branchClosure :: Program -> Int -> S.Set Word32 -> [Word32] -> S.Set Word32
branchClosure program bound scripted = go S.empty
 where
  go seen [] = seen
  go seen (address:rest)
    | S.size seen >= bound = seen
    | address `S.member` scripted = go seen rest
    | otherwise = case functionHolding program address of
        Just (start,size) | start `S.notMember` seen ->
          go (S.insert start seen) (rest ++ [target | offset <- [0,4..size-4],let pc = start + fromIntegral offset,Just target <- [branchTarget pc (programWord program pc)]])
        _ -> go seen rest

-- DemandJoin is a run that left one extent for the middle or the start of another without a
-- call: the index splits what the code treats as one function.
data Demand = DemandFunction Word32 | DemandJoin Word32 Word32 | DemandRead Word32 | DemandWrite Word32 deriving (Eq, Ord, Show)

-- mappedZero holds the pages of undeclared RAM a run touched; they start as zero.
data Mapping = Mapping
  { mappedFunctions :: S.Set Word32
  , mappedJoins :: S.Set (Word32,Word32)
  , mappedReads :: S.Set Word32
  , mappedWrites :: S.Set Word32
  , mappedZero :: S.Set Word32
  } deriving (Eq, Show)

emptyMapping :: Mapping
emptyMapping = Mapping S.empty S.empty S.empty S.empty S.empty

ramPageSize, imagePageSize :: Word32
ramPageSize = 0x1000
imagePageSize = 0x100

ramPage :: Word32 -> Word32
ramPage address = address .&. complement (ramPageSize - 1)

imagePage :: Word32 -> Word32
imagePage address = address .&. complement (imagePageSize - 1)

-- RAM through its cached and its uncached address. Everything above is a device.
ordinaryRam :: Word32 -> Bool
ordinaryRam address = address < 0x10000000 || (address >= 0x40000000 && address < 0x50000000)

deviceRegister :: Word32 -> Bool
deviceRegister address = address >= 0xfff00000

-- Nothing when the mapping already holds what the run asked for, or no memory backs it.
addDemand :: Program -> [Word32] -> Demand -> Mapping -> Maybe Mapping
addDemand program declared demand mapping = case demand of
  DemandFunction address -> do
    (start,_) <- functionHolding program address
    if start == address && start `S.notMember` mappedFunctions mapping then Just mapping { mappedFunctions = S.insert start (mappedFunctions mapping) } else Nothing
  DemandJoin from to -> do
    (first,firstSize) <- functionHolding program from
    (second,secondSize) <- functionHolding program to
    let joined = (min first second,max (first + fromIntegral firstSize) (second + fromIntegral secondSize))
    if first == second || joined `S.member` mappedJoins mapping || snd joined - fst joined > 0x8000 then Nothing else
      Just mapping { mappedJoins = S.insert joined (mappedJoins mapping),mappedFunctions = S.insert first (S.insert second (mappedFunctions mapping)) }
  DemandRead address -> page address False
  DemandWrite address -> page address True
 where
  page address write = case imageHolding program address of
    Just _
      | imagePage address `S.member` mappedWrites mapping -> Nothing
      | write -> Just mapping { mappedWrites = S.insert (imagePage address) (mappedWrites mapping) }
      | ramPage address `S.member` mappedReads mapping -> Nothing
      | otherwise -> Just mapping { mappedReads = S.insert (ramPage address) (mappedReads mapping) }
    Nothing
      | not (ordinaryRam address || isJust (programRegisters program) && deviceRegister address) || ramPage address `S.member` mappedZero mapping || ramPage address `elem` declared -> Nothing
      | otherwise -> Just mapping { mappedZero = S.insert (ramPage address) (mappedZero mapping) }

-- The pages an access of `size` bytes can reach, for a run that stopped in it. A multiple-register
-- transfer logs its first address only.
demanded :: Bool -> Word32 -> [Demand]
demanded write address = [(if write then DemandWrite else DemandRead) (address + offset) | offset <- [0,4..60]]

data Permission = Code | Data deriving (Eq, Show)
data Segment = Segment { segmentStart :: Word32, segmentPermission :: Permission, segmentContent :: B.ByteString } deriving (Eq, Show)

segmentEnd :: Segment -> Word32
segmentEnd segment = segmentStart segment + fromIntegral (B.length (segmentContent segment))

declaredFunctions :: Program -> Mapping -> [(Word32,Int)]
declaredFunctions program mapping = clip (foldl join [extent | start <- S.toAscList (mappedFunctions mapping),Just extent@(first,_) <- [functionHolding program start],first == start] (S.toAscList (mappedJoins mapping)))
 where
  join extents (low,high) =
    let (inside,outside) = L.partition (\(start,size) -> start < high && low < start + fromIntegral size) extents
        first = minimum (low : map fst inside)
        end = maximum (high : [start + fromIntegral size | (start,size) <- inside])
     in L.insert (first,fromIntegral (end - first)) outside
  clip ((start,size):rest@((next,_):_)) = (start,min size (fromIntegral (next-start))) : clip rest
  clip rest = rest

patchPages :: Patch -> [Word32]
patchPages (Patch (Address address) bytes)
  | B.null bytes = []
  | otherwise = [ramPage address,ramPage address + ramPageSize .. ramPage (address + fromIntegral (B.length bytes) - 1)]

-- `declared` are the patches that name memory the case owns, `initial` those that fill it.
segments :: Program -> [Segment] -> [Patch] -> [Patch] -> Mapping -> [Segment]
segments program fixed declared initial mapping = map fill (fixed ++ map ram (S.toAscList ramPages) ++ map writable (S.toAscList (mappedWrites mapping)) ++ code)
 where
  fixedPages = S.fromList [page | segment <- fixed,page <- [ramPage (segmentStart segment),ramPage (segmentStart segment) + ramPageSize .. ramPage (segmentEnd segment - 1)]]
  inImage address = maybe False (const True) (imageHolding program address)
  ramPages = S.filter (\page -> page `S.notMember` fixedPages && not (inImage page) && not (inImage (page+ramPageSize-1))) (S.unions [mappedZero mapping,S.fromList (concatMap patchPages (declared ++ initial))])
  ram page = Segment page Data (B.replicate (fromIntegral ramPageSize) 0)
  writable page = Segment page Data (imageSlice program page (fromIntegral imagePageSize))
  patchedImage = [page | page <- S.toAscList (S.fromList (concatMap patchPages (declared ++ initial))),inImage page]
  wanted = [(start,start + fromIntegral size) | (start,size) <- declaredFunctions program mapping] ++ [(page,page+ramPageSize) | page <- S.toAscList (mappedReads mapping) ++ patchedImage]
  code = [Segment start Code (imageSlice program start (fromIntegral (end-start))) | (start,end) <- foldl' without (bridged 0x800) (S.toAscList (mappedWrites mapping))]
  -- The native contract allows 128 regions.
  bridged gap
    | length spans <= 90 || gap >= 0x20000 = spans
    | otherwise = bridged (2*gap)
   where spans = join gap (M.toAscList (M.fromListWith max wanted))
  join :: Integer -> [(Word32,Word32)] -> [(Word32,Word32)]
  join gap ((start,end):(next,stop):rest)
    | toInteger next <= toInteger end + gap && imageOf start == imageOf next = join gap ((start,max end stop):rest)
    | otherwise = (start,end) : join gap ((next,stop):rest)
  join _ rest = rest
  imageOf address = imageBase <$> imageHolding program address
  without spans page = concat [filter (uncurry (<)) (if start < page+imagePageSize && page < end then [(start,min end page),(max start (page+imagePageSize),end)] else [(start,end)]) | (start,end) <- spans]
  fill segment = segment { segmentContent = foldl' (overlay (segmentStart segment)) (segmentContent segment) initial }

overlay :: Word32 -> B.ByteString -> Patch -> B.ByteString
overlay start bytes (Patch (Address address) value)
  | low >= high = bytes
  | otherwise = B.take (fromInteger (low-base)) bytes <> B.take (fromInteger (high-low)) (B.drop (fromInteger (low-toInteger address)) value) <> B.drop (fromInteger (high-base)) bytes
 where
  base = toInteger start
  low = max base (toInteger address)
  high = min (base + toInteger (B.length bytes)) (toInteger address + toInteger (B.length value))
