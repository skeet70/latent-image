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
    , "b93f9e311772c743688775e7d38afa01eaf2912c32f13de97a0e5ad023e8dda0"
    )
  , ( "saclac-image.symbols"
    , "eed32789dba7ec941cefb140d5225f798caa78d178b63b417e949a1998616328"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "eed32789dba7ec941cefb140d5225f798caa78d178b63b417e949a1998616328"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "eed32789dba7ec941cefb140d5225f798caa78d178b63b417e949a1998616328"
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
