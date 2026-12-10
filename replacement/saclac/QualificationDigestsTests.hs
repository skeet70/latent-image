module Main (main) where

import qualified Crypto.Hash.SHA256 as SHA256
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified FujiAF.Host as H
import Numeric (showHex)
import System.Environment (getArgs)

expected :: [(String, String)]
expected =
  [ ( "saclac-image.elf"
    , "a8e47be5d179c65474368e20018d07a4d88b519f3f99196b2bc2438495b2b6f5"
    )
  , ( "saclac-image.symbols"
    , "a99d65117434259f03678c8158e082dde1575190e9c168607de8f4aa0aa247e8"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "a99d65117434259f03678c8158e082dde1575190e9c168607de8f4aa0aa247e8"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "a99d65117434259f03678c8158e082dde1575190e9c168607de8f4aa0aa247e8"
    )
  ]

main :: IO ()
main = do
  paths <- getArgs
  H.ensure (length paths == length expected) "expected four artifact paths"
  mapM_ check (zip expected paths)
  where
    check ((label, want), path) = do
      got <- hexDigest <$> BL.readFile path
      H.ensure (got == want) (label ++ " digest " ++ got ++ " /= " ++ want)

hexDigest :: BL.ByteString -> String
hexDigest = concatMap byte . B.unpack . SHA256.hashlazy
  where
    byte value =
      let digits = showHex value ""
      in if length digits == 1 then '0' : digits else digits
